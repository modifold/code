use base64::{engine::general_purpose::STANDARD, Engine as _};
use chrono::{DateTime, Utc};
use once_cell::sync::Lazy;

static FONT_REGULAR_CSS: Lazy<Option<String>> = Lazy::new(|| load_font_data_uri("Inter_28pt-Regular.ttf"));
static FONT_MEDIUM_CSS: Lazy<Option<String>> = Lazy::new(|| load_font_data_uri("Inter_28pt-Medium.ttf"));
static FONT_BOLD_CSS: Lazy<Option<String>> = Lazy::new(|| load_font_data_uri("Inter_28pt-Bold.ttf"));

fn load_font_data_uri(name: &str) -> Option<String> {
	let candidates = [
		format!("assets/{name}"),
		format!("cronus/assets/{name}"),
	];
	for path in candidates {
		if let Ok(bytes) = std::fs::read(&path) {
			return Some(format!("data:font/ttf;base64,{}", STANDARD.encode(bytes)));
		}
	}
	None
}

fn embedded_fonts_css() -> String {
	let mut css = String::new();
	if let Some(ref uri) = *FONT_REGULAR_CSS {
		css.push_str(&format!(
			"@font-face {{ font-family: 'Inter Embed'; font-style: normal; font-weight: 400; src: url('{uri}') format('truetype'); }}\n"
		));
	}
	if let Some(ref uri) = *FONT_MEDIUM_CSS {
		css.push_str(&format!(
			"@font-face {{ font-family: 'Inter Embed'; font-style: normal; font-weight: 500; src: url('{uri}') format('truetype'); }}\n"
		));
	}
	if let Some(ref uri) = *FONT_BOLD_CSS {
		css.push_str(&format!(
			"@font-face {{ font-family: 'Inter Embed'; font-style: normal; font-weight: 700; src: url('{uri}') format('truetype'); }}\n"
		));
	}
	css
}

pub fn normalize_embed_theme(value: Option<&str>) -> &'static str {
	match value.unwrap_or("light").trim().to_lowercase().as_str() {
		"dark" => "dark",
		_ => "light",
	}
}

fn escape_xml(value: &str) -> String {
	value
		.replace('&', "&amp;")
		.replace('<', "&lt;")
		.replace('>', "&gt;")
		.replace('"', "&quot;")
		.replace('\'', "&#39;")
}

fn format_utc_label(iso: &str) -> String {
	let Ok(dt) = DateTime::parse_from_rfc3339(iso) else {
		return String::new();
	};
	let utc = dt.with_timezone(&Utc);
	let hour24: u32 = utc.format("%H").to_string().parse().unwrap_or(0);
	let (hour12, ampm) = match hour24 {
		0 => (12, "AM"),
		1..=11 => (hour24, "AM"),
		12 => (12, "PM"),
		_ => (hour24 - 12, "PM"),
	};
	format!("{} @ {hour12} {ampm} UTC", utc.format("%-m/%-d"))
}

fn get_nice_step(value: f64) -> f64 {
	let safe = value.max(1.0);
	let mag = 10f64.powf(safe.log10().floor());
	let norm = safe / mag;
	if norm <= 1.0 {
		1.0 * mag
	} else if norm <= 2.0 {
		2.0 * mag
	} else if norm <= 2.5 {
		2.5 * mag
	} else if norm <= 5.0 {
		5.0 * mag
	} else {
		10.0 * mag
	}
}

fn get_nice_chart_max(max_val: f64, rows_count: usize) -> f64 {
	let safe_max = max_val.ceil().max(10.0);
	let segments = (rows_count.max(2) - 1) as f64;
	get_nice_step(safe_max / segments) * segments
}

#[derive(Clone, Debug)]
pub struct EmbedPoint {
	pub day: String,
	pub players: f64,
	pub servers: f64,
}

pub fn render_project_analytics_embed_svg(
	project_title: &str,
	theme: &str,
	points: &[EmbedPoint],
	players_online_now: i64,
	active_servers_now: i64,
) -> String {
	let is_dark = theme == "dark";
	let (page, card, stat_bg, chart_card, chart_bg, text, text_muted, grid) = if is_dark {
		("#161617", "#232324", "#161617", "#232324", "#232324", "#eeeeee", "#969c9d", "#484848")
	} else {
		("#f5f5f5", "#ffffff", "#f5f5f5", "#ffffff", "#ffffff", "#000000", "#595959", "#d7d8db")
	};
	let servers_color = "#f45060";
	let players_color = "#14ae5c";

	let width = 1200.0f64;
	let height = 543.0f64;
	let chart_frame_x = 80.0f64;
	let chart_frame_y = 226.0f64;
	let chart_frame_w = 1038.0f64;
	let chart_frame_h = 154.0f64;
	let chart_x = chart_frame_x + 24.0;
	let chart_y = chart_frame_y + 14.0;
	let chart_w = chart_frame_w - 34.0;
	let chart_h = 160.0f64;
	let rows_count = 5usize;

	let usable: Vec<EmbedPoint> = if points.is_empty() {
		vec![EmbedPoint {
			day: Utc::now().to_rfc3339(),
			players: 0.0,
			servers: 0.0,
		}]
	} else {
		points.to_vec()
	};

	let max_metric = usable
		.iter()
		.flat_map(|p| [p.players, p.servers])
		.fold(0.0f64, f64::max);
	let y_max = get_nice_chart_max(max_metric, rows_count);
	let x_denom = (usable.len().saturating_sub(1)).max(1) as f64;

	let coords: Vec<(f64, f64, f64)> = usable
		.iter()
		.enumerate()
		.map(|(i, p)| {
			let x = chart_x + (i as f64 / x_denom) * chart_w;
			let sy = chart_y + chart_h - ((p.servers.max(0.0) / y_max) * chart_h);
			let py = chart_y + chart_h - ((p.players.max(0.0) / y_max) * chart_h);
			(x, sy, py)
		})
		.collect();

	let build_path = |is_server: bool| -> String {
		coords
			.iter()
			.enumerate()
			.map(|(i, (x, sy, py))| {
				let y = if is_server { sy } else { py };
				format!("{} {:.2} {:.2}", if i == 0 { "M" } else { "L" }, x, y)
			})
			.collect::<Vec<_>>()
			.join(" ")
	};

	let s_path = build_path(true);
	let p_path = build_path(false);
	let first_x = coords.first().map(|c| c.0).unwrap_or(chart_x);
	let last_x = coords.last().map(|c| c.0).unwrap_or(chart_x);
	let baseline = chart_y + chart_h;
	let s_area = format!("{s_path} L {last_x:.2} {baseline:.2} L {first_x:.2} {baseline:.2} Z");
	let p_area = format!("{p_path} L {last_x:.2} {baseline:.2} L {first_x:.2} {baseline:.2} Z");

	let mut grid_lines = String::new();
	let mut y_labels = String::new();
	for i in 0..rows_count {
		let val = ((y_max / (rows_count - 1) as f64) * ((rows_count - 1 - i) as f64)).round() as i64;
		let y = chart_y + (chart_h / (rows_count - 1) as f64) * (i as f64);
		grid_lines.push_str(&format!(
			r#"<line x1="{chart_x}" y1="{y}" x2="{}" y2="{y}" stroke="{grid}" stroke-width="1" stroke-dasharray="6 8" />"#,
			chart_x + chart_w
		));
		y_labels.push_str(&format!(
			r#"<text class="embed-font" x="{}" y="{}" fill="{text_muted}" font-size="16" text-anchor="end">{val}</text>"#,
			chart_x - 14.0,
			y + 6.0
		));
	}

	let first_label = escape_xml(&format_utc_label(&usable.first().unwrap().day));
	let last_label = escape_xml(&format_utc_label(&usable.last().unwrap().day));
	let servers_peak = usable.iter().map(|p| p.servers as i64).max().unwrap_or(0);
	let players_peak = usable.iter().map(|p| p.players as i64).max().unwrap_or(0);
	let safe_title = escape_xml(if project_title.is_empty() { "Project" } else { project_title });
	let last_pt = coords.last().copied().unwrap_or((chart_x, baseline, baseline));

	format!(
		r#"<svg width="{width}" height="{height}" viewBox="0 0 {width} {height}" fill="none" xmlns="http://www.w3.org/2000/svg">
<style>{fonts}.embed-font {{ font-family: 'Inter Embed', Inter, Segoe UI, Arial, sans-serif; }}</style>
<rect x="0" y="0" width="{width}" height="{height}" rx="20" fill="{page}" />
<rect x="24" y="24" width="{card_w}" height="128" rx="22" fill="{card}" />
<rect x="24" y="170" width="{card_w}" height="280" rx="22" fill="{chart_card}" />
<text class="embed-font" x="52" y="64" fill="{text}" font-size="22" font-weight="600">{safe_title}</text>
<text class="embed-font" x="52" y="96" fill="{text_muted}" font-size="18">Analytics • Last 30 days (UTC)</text>
<text class="embed-font" x="52" y="131" fill="{text_muted}" font-size="18">Players peak {players_peak} • Servers peak {servers_peak}</text>
<rect x="736" y="46" width="200" height="84" rx="20" fill="{stat_bg}" />
<text class="embed-font" x="760" y="75" fill="{text_muted}" font-size="16">Active servers</text>
<text class="embed-font" x="760" y="114" fill="{text}" font-size="30" font-weight="700">{active_servers_now}</text>
<rect x="952" y="46" width="200" height="84" rx="20" fill="{stat_bg}" />
<text class="embed-font" x="976" y="75" fill="{text_muted}" font-size="16">Online now</text>
<text class="embed-font" x="976" y="114" fill="{text}" font-size="30" font-weight="700">{players_online_now}</text>
<text class="embed-font" x="52" y="208" fill="{text}" font-size="20" font-weight="700">Servers and players online</text>
<rect x="{chart_frame_x}" y="{chart_frame_y}" width="{chart_frame_w}" height="{chart_frame_h}" rx="12" fill="{chart_bg}" />
{grid_lines}{y_labels}
<path d="{s_area}" fill="rgba(244,80,96,0.10)" />
<path d="{p_area}" fill="rgba(20,174,92,0.12)" />
<path d="{s_path}" stroke="{servers_color}" stroke-width="3.2" stroke-linecap="round" stroke-linejoin="round" />
<path d="{p_path}" stroke="{players_color}" stroke-width="3.2" stroke-linecap="round" stroke-linejoin="round" />
<circle cx="{lx:.2}" cy="{lsy:.2}" r="4.5" fill="{servers_color}" />
<circle cx="{lx:.2}" cy="{lpy:.2}" r="4.5" fill="{players_color}" />
<circle cx="500" cy="426" r="8" fill="{players_color}" />
<text class="embed-font" x="516" y="432" fill="{players_color}" font-size="18">Players</text>
<circle cx="620" cy="426" r="8" fill="{servers_color}" />
<text class="embed-font" x="636" y="432" fill="{servers_color}" font-size="18">Servers</text>
<text class="embed-font" x="{chart_x}" y="430" fill="{text_muted}" font-size="16">{first_label}</text>
<text class="embed-font" x="{rx}" y="430" fill="{text_muted}" font-size="16" text-anchor="end">{last_label}</text>
</svg>"#,
		fonts = embedded_fonts_css(),
		card_w = width - 48.0,
		lx = last_pt.0,
		lsy = last_pt.1,
		lpy = last_pt.2,
		rx = chart_x + chart_w,
	)
}