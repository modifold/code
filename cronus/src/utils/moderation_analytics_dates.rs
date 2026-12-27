use crate::error::AppError;
use chrono::{DateTime, Duration, NaiveDate, Utc};

pub fn get_analytics_period(from_raw: Option<&str>, to_raw: Option<&str>) -> Result<(String, String, String, String, i64), AppError> {
	let today = Utc::now().date_naive();
	let from_date = match from_raw.filter(|s| !s.is_empty()) {
		Some(s) => NaiveDate::parse_from_str(s, "%Y-%m-%d")
			.map_err(|_| AppError::bad_request("invalid_dates"))?,
		None => today - Duration::days(29),
	};
	let to_date = match to_raw.filter(|s| !s.is_empty()) {
		Some(s) => NaiveDate::parse_from_str(s, "%Y-%m-%d")
			.map_err(|_| AppError::bad_request("invalid_dates"))?,
		None => today,
	};

	let days = (to_date - from_date).num_days() + 1;
	let min_date = NaiveDate::from_ymd_opt(1970, 1, 1).unwrap();
	if !(1..=366).contains(&days) || (from_date - Duration::days(days)) < min_date {
		return Err(AppError::bad_request("invalid_dates"));
	}

	let prev_from = from_date - Duration::days(days);
	let prev_to = from_date - Duration::days(1);

	Ok((
		from_date.format("%Y-%m-%d").to_string(),
		to_date.format("%Y-%m-%d").to_string(),
		prev_from.format("%Y-%m-%d").to_string(),
		prev_to.format("%Y-%m-%d").to_string(),
		days,
	))
}

pub fn day_series(from: &str, to: &str) -> Vec<String> {
	let Ok(mut cur) = NaiveDate::parse_from_str(from, "%Y-%m-%d") else {
		return Vec::new();
	};
	let Ok(end) = NaiveDate::parse_from_str(to, "%Y-%m-%d") else {
		return Vec::new();
	};
	let mut out = Vec::new();
	while cur <= end {
		out.push(cur.format("%Y-%m-%d").to_string());
		cur += Duration::days(1);
	}
	out
}

pub fn parse_rfc3339_or_ymd(s: &str) -> Option<DateTime<Utc>> {
	DateTime::parse_from_rfc3339(s).ok().map(|d| d.with_timezone(&Utc))
}