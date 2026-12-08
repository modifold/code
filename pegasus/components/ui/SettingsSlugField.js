import { useEffect, useId, useRef } from "react";
import { useTranslations } from "next-intl";
import { SLUG_MAX_LENGTH } from "@/utils/slug";

export default function SettingsSlugField({ label, placeholder, hint, value, onChange, disabled, status, reason }) {
	const t = useTranslations("Common.slugAvailability");
	const id = useId();
	const statusId = `${id}-status`;
	const hintId = `${id}-hint`;
	const invalid = status === "invalid";
	const messageKey = invalid ? `errors.${reason}` : status;
	const message = messageKey ? t(t.has(messageKey) ? messageKey : "errors.invalid_format") : "";
	const inputRef = useRef(null);
	const statusRef = useRef(null);

	useEffect(() => {
		if(!message || document.activeElement !== inputRef.current) return;

		const frame = requestAnimationFrame(() => {
			const input = inputRef.current;
			const bar = document.querySelector(".unsaved-changes-bar__wrap");
			if(!bar || document.activeElement !== input) return;

			const field = input.getBoundingClientRect();
			if(field.top < 0 || field.bottom > window.innerHeight) return;

			const overlap = statusRef.current.getBoundingClientRect().bottom + 8 - bar.getBoundingClientRect().top;
			if(overlap > 0) window.scrollBy({ top: overlap, behavior: "instant" });
		});

		return () => cancelAnimationFrame(frame);
	}, [message]);

	return (
		<>
			<label htmlFor={id} className="blog-settings__field-title">{label}</label>
			<div className={`field field--default blog-settings__input${invalid ? " field--invalid" : ""}`}>
				<label className="field__wrapper settings-slug__input">
					<input
						id={id}
						ref={inputRef}
						type="text"
						name="slug"
						value={value}
						onChange={(event) => onChange(event.target.value.toLowerCase())}
						placeholder={placeholder}
						className="text-input"
						maxLength={SLUG_MAX_LENGTH}
						autoComplete="off"
						autoCapitalize="none"
						spellCheck={false}
						disabled={disabled}
						aria-invalid={invalid || undefined}
						aria-describedby={[message && statusId, hint && hintId].filter(Boolean).join(" ") || undefined}
					/>

					<div aria-hidden="true" className="counter">{value.length}/{SLUG_MAX_LENGTH}</div>
				</label>

				<p id={statusId} ref={statusRef} role="status" className={`settings-slug__status${status ? ` settings-slug__status--${status}` : ""}`}>
					{invalid && (
						<svg xmlns="http://www.w3.org/2000/svg" aria-hidden="true" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-circle-x preview-icon">
							<circle cx="12" cy="12" r="10" />
							<path d="m15 9-6 6" />
							<path d="m9 9 6 6" />
						</svg>
					)}

					{status === "available" && (
						<svg xmlns="http://www.w3.org/2000/svg" aria-hidden="true" width="16" height="16" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" className="lucide lucide-circle-check preview-icon">
							<circle cx="12" cy="12" r="10" />
							<path d="m16 9-5.5 5.5L8 12" />
						</svg>
					)}

					{message}
				</p>

				{hint && <p id={hintId}>{hint}</p>}
			</div>
		</>
	);
}