use crate::{
	clients::storage::{public_cdn_url, StorageClients, StorageScope, IMMUTABLE_CACHE_CONTROL},
	error::AppError,
};
use actix_web::http::StatusCode;
use image::{
	codecs::{gif::GifEncoder, jpeg::JpegEncoder, png::PngEncoder, webp::WebPEncoder},
	imageops::FilterType,
	DynamicImage, GenericImageView, ImageFormat,
};
use once_cell::sync::Lazy;
use std::io::Cursor;
use tokio::sync::Semaphore;
use uuid::Uuid;

const MAX_DECODED_PIXELS: u64 = 40_000_000;
const MAX_OUTPUT_BYTES: usize = 20 * 1024 * 1024;
static DECODER_SEMAPHORE: Lazy<Semaphore> = Lazy::new(|| Semaphore::new(2));

#[derive(Clone, Debug)]
pub struct ProcessedImage {
	pub buffer: Vec<u8>,
	pub color: Option<u32>,
	pub extension: &'static str,
	pub mime_type: &'static str,
}

#[derive(Clone, Copy, Debug)]
pub struct ResizeOptions {
	pub width: u32,
	pub height: u32,
	pub cover: bool,
}

#[derive(Clone, Debug, Default)]
pub struct ProcessImageOptions {
	pub keep_webp: bool,
	pub keep_format: bool,
	pub expected_format: Option<ImageFormat>,
	pub color: bool,
	pub resize: Option<ResizeOptions>,
	pub flatten_animation: bool,
}

pub async fn process_image(bytes: &[u8], opts: ProcessImageOptions) -> Result<ProcessedImage, AppError> {
	if bytes.is_empty() {
		return Err(AppError::status_msg(
			StatusCode::UNSUPPORTED_MEDIA_TYPE,
			"Image body is required",
		));
	}

	let _permit = DECODER_SEMAPHORE
		.try_acquire()
		.map_err(|_| AppError::status_msg(StatusCode::TOO_MANY_REQUESTS, "Image processing is busy"))?;

	let bytes_owned = bytes.to_vec();
	tokio::task::spawn_blocking(move || process_image_blocking(&bytes_owned, opts))
		.await
		.map_err(|e| AppError::internal(format!("Image worker join error: {e}")))?
}

fn process_image_blocking(bytes: &[u8], opts: ProcessImageOptions) -> Result<ProcessedImage, AppError> {
	let format = image::guess_format(bytes).map_err(|_| {
		AppError::status_msg(
			StatusCode::UNSUPPORTED_MEDIA_TYPE,
			"Invalid or unsupported image file",
		)
	})?;

	if !matches!(
		format,
		ImageFormat::Gif | ImageFormat::Jpeg | ImageFormat::Png | ImageFormat::WebP
	) {
		return Err(AppError::status_msg(
			StatusCode::UNSUPPORTED_MEDIA_TYPE,
			"Image content does not match an allowed format",
		));
	}

	if let Some(expected) = opts.expected_format {
		if format != expected {
			return Err(AppError::status_msg(
				StatusCode::UNSUPPORTED_MEDIA_TYPE,
				"Image content does not match an allowed format",
			));
		}
	}

	let mut img = image::load_from_memory_with_format(bytes, format).map_err(|_| {
		AppError::status_msg(
			StatusCode::UNSUPPORTED_MEDIA_TYPE,
			"Invalid or unsupported image file",
		)
	})?;

	let (w, h) = img.dimensions();
	if w == 0 || h == 0 || u64::from(w) * u64::from(h) > MAX_DECODED_PIXELS {
		return Err(AppError::status_msg(
			StatusCode::UNSUPPORTED_MEDIA_TYPE,
			"Image dimensions or frame count exceed the limit",
		));
	}

	if let Some(resize) = opts.resize {
		img = if resize.cover {
			img.resize_to_fill(resize.width, resize.height, FilterType::Lanczos3)
		} else {
			img.resize(resize.width, resize.height, FilterType::Lanczos3)
		};
	}

	let output_format = if opts.keep_format
		|| (!opts.flatten_animation && format == ImageFormat::Gif)
		|| (opts.keep_webp && format == ImageFormat::WebP)
	{
		format
	} else {
		ImageFormat::WebP
	};

	let mut out = Cursor::new(Vec::new());
	match output_format {
		ImageFormat::Jpeg => {
			let rgb = img.to_rgb8();
			let mut enc = JpegEncoder::new_with_quality(&mut out, 85);
			enc.encode_image(&rgb).map_err(|e| AppError::internal(e))?;
		}
		ImageFormat::Png => {
			let rgba = img.to_rgba8();
			let enc = PngEncoder::new(&mut out);
			img.write_with_encoder(enc).map_err(|e| AppError::internal(e))?;
			let _ = rgba;
		}
		ImageFormat::Gif => {
			let rgba = img.to_rgba8();
			let mut enc = GifEncoder::new(&mut out);
			enc.encode(rgba.as_raw(), rgba.width(), rgba.height(), image::ExtendedColorType::Rgba8)
				.map_err(|e| AppError::internal(e))?;
		}
		_ => {
			let rgba = img.to_rgba8();
			let enc = WebPEncoder::new_lossless(&mut out);
			enc.encode(rgba.as_raw(), rgba.width(), rgba.height(), image::ExtendedColorType::Rgba8)
				.map_err(|e| AppError::internal(e))?;
		}
	}

	let buffer = out.into_inner();
	if buffer.len() > MAX_OUTPUT_BYTES {
		return Err(AppError::status_msg(
			StatusCode::PAYLOAD_TOO_LARGE,
			"Processed image exceeds the size limit",
		));
	}

	let dominant_color = if opts.color {
		extract_dominant_color(&img)
	} else {
		None
	};

	let (extension, mime_type) = match output_format {
		ImageFormat::Gif => ("gif", "image/gif"),
		ImageFormat::Jpeg => ("jpg", "image/jpeg"),
		ImageFormat::Png => ("png", "image/png"),
		_ => ("webp", "image/webp"),
	};

	Ok(ProcessedImage {
		buffer,
		color: dominant_color,
		extension,
		mime_type,
	})
}

pub async fn store_image(
	storage: &StorageClients,
	prefix: &str,
	img: &ProcessedImage,
) -> Result<(String, String), AppError> {
	let key = format!("{}/{}.{}", prefix.trim_end_matches('/'), Uuid::new_v4(), img.extension);
	storage
		.put_bytes(
			StorageScope::Public,
			&key,
			img.buffer.clone(),
			Some(img.mime_type),
			Some(IMMUTABLE_CACHE_CONTROL),
		)
		.await
		.map_err(AppError::internal)?;
	let url = public_cdn_url(&key);
	Ok((key, url))
}

pub fn extract_dominant_color(img: &DynamicImage) -> Option<u32> {
	let (w, h) = img.dimensions();
	if w == 0 || h == 0 {
		return None;
	}
	let sample = if w > 128 || h > 128 {
		img.resize(128, 128, FilterType::Triangle)
	} else {
		img.clone()
	};
	let rgb = sample.to_rgb8();
	if let Ok(palette) = color_thief::get_palette(rgb.as_raw(), color_thief::ColorFormat::Rgb, 10, 2) {
		if let Some(c) = palette.first() {
			return Some((u32::from(c.r) << 16) | (u32::from(c.g) << 8) | u32::from(c.b));
		}
	}
	let tiny = sample.resize_exact(1, 1, FilterType::Triangle).to_rgb8();
	let p = tiny.get_pixel(0, 0);
	Some((u32::from(p[0]) << 16) | (u32::from(p[1]) << 8) | u32::from(p[2]))
}