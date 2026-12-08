import { useId } from "react";
import { useTranslations } from "next-intl";
import { normalizeOneTimeCode, ONE_TIME_CODE_LENGTH } from "@/utils/auth/oneTimeCode";

export default function OneTimeCodeField({ id, label, placeholder, value, onChange, disabled, ref }) {
	const t = useTranslations("Common");
	const errorId = useId();
	const tooLong = value.length > ONE_TIME_CODE_LENGTH;

	const handlePaste = (event) => {
		const code = normalizeOneTimeCode(event.clipboardData.getData("text"));
		if(code.length < ONE_TIME_CODE_LENGTH) return;

		event.preventDefault();
		onChange(code);
	};

	return (
		<div className={`field field--default one-time-code-field${tooLong ? " field--invalid" : ""}`}>
			<label className="field__wrapper">
				<input
					id={id}
					ref={ref}
					type="text"
					name="code"
					className="text-input"
					inputMode="numeric"
					autoComplete="one-time-code"
					aria-label={label}
					aria-invalid={tooLong || undefined}
					aria-describedby={tooLong ? errorId : undefined}
					placeholder={placeholder}
					value={value}
					disabled={disabled}
					onChange={(event) => onChange(normalizeOneTimeCode(event.target.value))}
					onPaste={handlePaste}
				/>
			</label>

			{tooLong && <p id={errorId} className="field-error" role="alert">{t("oneTimeCodeFormat")}</p>}
		</div>
	);
}