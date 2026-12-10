"use client";

import { useEffect, useId, useRef, useState } from "react";
import { useQuery } from "@tanstack/react-query";
import { useTranslations } from "next-intl";
import { toast } from "react-toastify";
import { apiFetch } from "@/utils/api/client";
import { supportProviders } from "@/utils/authorSupport";
import styles from "./AuthorSupportButton.module.css";

export default function AuthorSupportButton({ endpoint, className = `button--size-l button--type-minimal ${styles.button}` }) {
	const t = useTranslations("AuthorSupport");
	const tCommon = useTranslations("Common");
	const dialogRef = useRef(null);
	const titleId = useId();
	const [widget, setWidget] = useState(null);
	const { data: recipient, isFetching, refetch } = useQuery({
		queryKey: ["author-support", endpoint],
		queryFn: async ({ signal }) => {
			const response = await apiFetch(endpoint, { cache: "no-store", signal });
			if(!response.ok) {
				throw new Error("Unable to load author support");
			}
			return (await response.json()).recipient;
		},
		retry: false,
		staleTime: 0,
		refetchOnMount: "always",
	});

	const handleOpen = async () => {
		if(isFetching) {
			return;
		}

		const result = await refetch();
		if(result.isError) {
			toast.error(t("unavailable"));
			return;
		}
		if(result.data) {
			setWidget({ recipient: result.data, isOpen: true });
		}
	};

	const loadedRecipient = widget?.recipient.widgetUrl === recipient?.widgetUrl ? widget?.recipient : null;
	const isOpen = Boolean(loadedRecipient && widget.isOpen);
	const title = loadedRecipient ? t("title", { name: loadedRecipient.name }) : "";
	const provider = supportProviders.find(({ id }) => id === loadedRecipient?.provider) || supportProviders[0];

	useEffect(() => {
		const dialog = dialogRef.current;
		if(isOpen && !dialog.open) {
			dialog.showModal();
		} else if(!isOpen && dialog.open) {
			dialog.close();
		}
	}, [isOpen]);

	const handleClose = () => {
		setWidget((current) => current?.isOpen ? { ...current, isOpen: false } : current);
	};

	const handleBackdropClick = (event) => {
		const dialog = event.currentTarget;
		if(event.target !== dialog) {
			return;
		}

		const { top, right, bottom, left } = dialog.getBoundingClientRect();
		if(event.clientX < left || event.clientX > right || event.clientY < top || event.clientY > bottom) {
			dialog.close();
		}
	};

	return (
		<>
			{recipient && (
				<button className={`button button--with-icon button--active-transform ${className} ${styles.sparkleButton}`} type="button" aria-haspopup="dialog" aria-busy={isFetching} aria-disabled={isFetching} onClick={handleOpen}>
					<svg className="icon lucide lucide-coffee" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
						<path d="M10 2v2" />
						<path d="M14 2v2" />
						<path d="M16 8a1 1 0 0 1 1 1v8a4 4 0 0 1-4 4H7a4 4 0 0 1-4-4V9a1 1 0 0 1 1-1h14a4 4 0 1 1 0 8h-1" />
						<path d="M6 2v2" />
					</svg>
					
					{t("button")}
				</button>
			)}

			<dialog ref={dialogRef} aria-labelledby={titleId} className={`modal-window ${styles.modal}`} onClose={handleClose} onClick={handleBackdropClick}>
				<header className="modal-window__header">
					<h2 id={titleId} className={`modal-window__title ${styles.title}`}>{title}</h2>
					
					{loadedRecipient?.provider === "ko_fi" && (
						<a className={`icon-button modal-window__icon-action ${styles.externalLink}`} href={loadedRecipient.profileUrl} target="_blank" rel="noopener noreferrer" aria-label={t("openKoFi")}>
							<svg className="icon" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
								<path d="M15 3h6v6m0-6-9 9" />
								<path d="M18 13v6a2 2 0 0 1-2 2H5a2 2 0 0 1-2-2V8a2 2 0 0 1 2-2h6" />
							</svg>
						</a>
					)}
					
					<button className="icon-button modal-window__close" type="button" aria-label={tCommon("close")} onClick={() => dialogRef.current.close()}>
						<svg className="icon" width="20" height="20" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" aria-hidden="true">
							<path d="m18 6-12 12M6 6l12 12" />
						</svg>
					</button>
				</header>

				{loadedRecipient && (
					<iframe className={styles.frame} key={loadedRecipient.widgetUrl} title={t("frameTitle", { provider: provider.name })} src={loadedRecipient.widgetUrl} allow="publickey-credentials-get *; payment *" />
				)}
			</dialog>
		</>
	);
}