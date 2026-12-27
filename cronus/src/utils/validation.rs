use crate::error::AppError;
use validator::{Validate, ValidationErrors};

fn format_validation_errors(errors: &ValidationErrors) -> String {
	for (field, err_kind) in errors.errors() {
		match err_kind {
			validator::ValidationErrorsKind::Field(list) => {
				if let Some(first) = list.first() {
					if let Some(ref msg) = first.message {
						return msg.to_string();
					}
					return format!("Invalid {field}: {}", first.code);
				}
			}
			validator::ValidationErrorsKind::Struct(nested) => {
				return format_validation_errors(nested);
			}
			validator::ValidationErrorsKind::List(map) => {
				if let Some((_, nested)) = map.iter().next() {
					return format_validation_errors(nested);
				}
			}
		}
	}
	"Invalid request payload".to_string()
}

pub fn validate_dto<T: Validate>(dto: &T) -> Result<(), AppError> {
	dto.validate()
		.map_err(|errs| AppError::bad_request(format_validation_errors(&errs)))
}