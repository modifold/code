import { useTranslations } from "next-intl";

export default function DiscardDraftPanel({ onContinue, onDiscard }) {
	const t = useTranslations("Common.discardDraft");

	return (
		<div className="modal-window__content draft-discard-panel">
			<div className="draft-discard-panel__actions">
				<button type="button" className="button button--size-m button--type-minimal" onClick={onContinue} autoFocus>
					{t("continue")}
				</button>
				<button type="button" className="button button--size-m button--type-danger" onClick={onDiscard}>
					{t("discard")}
				</button>
			</div>
		</div>
	);
}