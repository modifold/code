use actix_web::{
	http::{Method, StatusCode},
	test as actix_test, App, ResponseError,
};
use cronus_rust::{
	config::Config,
	error::AppError,
	middleware::{
		auth::{sign_access_token, verify_access_token},
		rate_limit::{
			is_icon_editor_file_request, is_prefab_asset_request, is_sensitive_auth_request,
		},
	},
	routes::{self, system},
	utils::{
		images::extract_dominant_color,
		license::{get_local_spdx_license, validate_and_normalize_license},
		security::constant_time_eq,
		slug::{normalize_slug_input, validate_slug},
		telemetry::{init_sentry, TelemetrySink},
		validation::validate_dto,
	},
};
use image::{DynamicImage, Rgb, RgbImage};
use secrecy::{ExposeSecret, SecretString};
use validator::Validate;

#[test]
fn jwt_sign_and_verify_roundtrip() {
	let token = sign_access_token(42, 3, "test-jwt-secret").expect("sign token");
	let (user_id, session_version) =
		verify_access_token(&token, "test-jwt-secret").expect("verify token");
	assert_eq!(user_id, 42);
	assert_eq!(session_version, 3);
}

#[test]
fn bcrypt_hash_and_verify_compatible() {
	let hash = bcrypt::hash("super-secret-password", 4).expect("hash");
	assert!(bcrypt::verify("super-secret-password", &hash).expect("verify"));
	assert!(!bcrypt::verify("wrong-password", &hash).expect("verify wrong"));
}

#[test]
fn slug_normalization_and_validation() {
	assert_eq!(
		normalize_slug_input("My_Awesome--Mod!123", 64),
		"myawesome--mod123"
	);
	let valid = validate_slug("cool-mod-1", 4, 64, false);
	assert!(valid.valid);
	assert_eq!(valid.normalized, "cool-mod-1");

	let short = validate_slug("ab", 4, 64, false);
	assert!(!short.valid);
	assert_eq!(short.reason, Some("too_short"));

	let bad_dashes = validate_slug("--bad-", 4, 64, false);
	assert!(!bad_dashes.valid);
}

#[test]
fn app_error_status_and_json_format() {
	let err = AppError::bad_request("Invalid input");
	let resp = err.error_response();
	assert_eq!(resp.status(), StatusCode::BAD_REQUEST);

	let not_found = AppError::not_found("Missing");
	assert_eq!(not_found.error_response().status(), StatusCode::NOT_FOUND);
}

#[actix_web::test]
async fn routes_register_cleanly_without_conflicts() {
	let config = Config::from_env();
	let app = actix_test::init_service(
		App::new()
			.service(system::health)
			.configure(|cfg| routes::configure(cfg, &config)),
	)
	.await;

	let health_req = actix_test::TestRequest::get().uri("/health").to_request();
	let health_resp = actix_test::call_service(&app, health_req).await;
	assert_ne!(health_resp.status(), StatusCode::NOT_FOUND);

	for missing in [
		"/v3/projects",
		"/v3/nonexistent-route-check",
		"/v2/nonexistent-route-check",
		"/v1/nonexistent-route-check",
		"/nonexistent-route-check",
	] {
		let req = actix_test::TestRequest::get().uri(missing).to_request();
		let resp = actix_test::call_service(&app, req).await;
		assert_eq!(resp.status(), StatusCode::NOT_FOUND, "missing path {missing}");
	}

	for registered in [
		"/projects",
		"/v2/projects",
		"/v1/projects",
		"/discover",
		"/v2/discover",
		"/version/test",
		"/v2/version/test",
	] {
		let req = actix_test::TestRequest::get().uri(registered).to_request();
		let resp = actix_test::call_service(&app, req).await;
		assert_ne!(
			resp.status(),
			StatusCode::NOT_FOUND,
			"expected registered route for {registered}"
		);
	}
}

#[test]
fn rate_limit_path_matchers_support_all_api_prefixes() {
	for prefix in ["", "/v2", "/v1"] {
		assert!(is_icon_editor_file_request(
			&Method::GET,
			&format!("{prefix}/icon-editor/demo/file")
		));
		assert!(!is_icon_editor_file_request(
			&Method::POST,
			&format!("{prefix}/icon-editor/demo/file")
		));

		assert!(is_prefab_asset_request(
			&Method::GET,
			&format!("{prefix}/prefabs/assets/icon.png")
		));

		assert!(is_sensitive_auth_request(
			&Method::POST,
			&format!("{prefix}/auth/email-login")
		));
		assert!(is_sensitive_auth_request(
			&Method::GET,
			&format!("{prefix}/auth/github-start")
		));
		assert!(!is_sensitive_auth_request(
			&Method::GET,
			&format!("{prefix}/auth/me")
		));
	}
}

#[test]
fn secrecy_redacts_debug_and_subtle_compares_constant_time() {
	let secret = SecretString::from("super-secret-value-123".to_string());
	let dbg = format!("{secret:?}");
	assert!(!dbg.contains("super-secret-value-123"));
	assert!(constant_time_eq(secret.expose_secret(), "super-secret-value-123"));
	assert!(!constant_time_eq(secret.expose_secret(), "super-secret-value-124"));
	assert!(!constant_time_eq(secret.expose_secret(), "short"));
}

#[test]
fn validator_dto_validates_and_formats_errors() {
	#[derive(Validate)]
	struct SampleDto {
		#[validate(email(message = "Invalid email"))]
		email: String,
		#[validate(length(min = 3, max = 10, message = "Invalid name"))]
		name: String,
	}

	let ok = SampleDto {
		email: "user@example.com".to_string(),
		name: "modifold".to_string(),
	};
	assert!(validate_dto(&ok).is_ok());

	let bad = SampleDto {
		email: "not-an-email".to_string(),
		name: "ab".to_string(),
	};
	let err = validate_dto(&bad).expect_err("should fail validation");
	assert_eq!(err.error_response().status(), StatusCode::BAD_REQUEST);
}

#[test]
fn color_thief_extracts_dominant_color() {
	let mut img = RgbImage::new(32, 32);
	for px in img.pixels_mut() {
		*px = Rgb([20, 174, 92]);
	}
	let color = extract_dominant_color(&DynamicImage::ImageRgb8(img)).expect("dominant color");
	let r = (color >> 16) & 0xff;
	let g = (color >> 8) & 0xff;
	let b = color & 0xff;
	assert!(g > r && g > b, "expected green-dominant color, got #{color:06x}");
}

#[test]
fn spdx_validates_and_resolves_local_licenses() {
	let mit = validate_and_normalize_license(Some("mit"), None).expect("MIT");
	assert_eq!(mit.id, "MIT");
	assert_eq!(mit.name, "MIT License");

	let arr = validate_and_normalize_license(Some("no-license"), None).expect("arr");
	assert_eq!(arr.id, "arr");

	let custom = validate_and_normalize_license(Some("custom"), Some("My Custom")).expect("custom");
	assert_eq!(custom.id, "custom");
	assert_eq!(custom.name, "My Custom");

	assert!(validate_and_normalize_license(Some("NOT-A-REAL-LICENSE-XYZ"), None).is_err());

	let (id, name, text) = get_local_spdx_license("mit").expect("local MIT text");
	assert_eq!(id, "MIT");
	assert_eq!(name, "MIT License");
	assert!(text.contains("Permission is hereby granted"));
}

#[actix_web::test]
async fn sentry_noop_without_dsn_and_prometheus_registers() {
	let mut config = Config::from_env();
	config.sentry_dsn = None;
	assert!(init_sentry(&config).is_none());

	let registry = prometheus::Registry::new();
	let pool = sqlx::mysql::MySqlPoolOptions::new()
		.connect_lazy("mysql://user:pass@127.0.0.1:3306/modifold")
		.expect("lazy pool");
	let sink = TelemetrySink::start(None, pool, &registry);
	sink.record_download_audit(cronus_rust::utils::telemetry::DownloadAuditRow {
		ts: "2026-12-27 00:00:00.000".to_string(),
		project_id: "p1".to_string(),
		project_slug: "demo".to_string(),
		version_id: "v1".to_string(),
		country: "BR".to_string(),
		client_ip: "203.0.113.10".to_string(),
		user_agent: "curl/8.0".to_string(),
		referer: String::new(),
		counted: 1,
		reason: "counted".to_string(),
		source: "api".to_string(),
	});
	let metric_names: Vec<String> = registry
		.gather()
		.into_iter()
		.map(|mf| mf.get_name().to_string())
		.collect();
	assert!(metric_names.contains(&"cronus_downloads_total".to_string()));
}