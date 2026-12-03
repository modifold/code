"use client";
import { apiClient, apiFetch } from "@/utils/api/client";

import { useQuery } from "@tanstack/react-query";
import { useEffect, useRef, useState } from "react";
import Link from "@/components/ui/AppLink";
import Modal from "@/components/ui/AppModal";
import { useRouter } from "next/navigation";
import { useTranslations } from "next-intl";
import { toast } from "react-toastify";
import { useAuth } from "@/components/providers/AuthProvider";
import { getProjectPath } from "@/utils/projectRoutes";


export default function ModJamSubmitProjectModal({ isOpen, jam, authToken, submissions = [], onRequestClose }) {
	const t = useTranslations("ModJamsPage");
	const router = useRouter();
	const { user } = useAuth();
	const projectFieldRef = useRef(null);
	const [projectId, setProjectId] = useState("");
	const [submitting, setSubmitting] = useState(false);
	const [isProjectPopoverOpen, setIsProjectPopoverOpen] = useState(false);
	const currentUserSubmission = user?.id ? submissions.find((submission) => Number(submission.submitter?.id) === Number(user.id)) : null;
	const { data: projects = [], isLoading, error } = useQuery({
		queryKey: ["jam-submittable-projects", user?.id],
		enabled: Boolean(isOpen && isProjectPopoverOpen && user?.id && !currentUserSubmission),
		queryFn: async ({ signal }) => {
			const matchingProjects = [];
			let page = 1;
			let totalPages;
			do {
				const { data } = await apiClient.get("/projects/user/projects", { params: { page, limit: 100 }, signal });
				matchingProjects.push(...(data.projects || []).filter((project) => project.project_type === "mod"));
				totalPages = Number(data.totalPages) || 1;
				page++;
			} while(page <= totalPages);
			return matchingProjects;
		},
	});
	const selectedProject = projects.find((project) => String(project.id) === String(projectId));

	useEffect(() => {
		if(!isOpen) {
			setIsProjectPopoverOpen(false);
		}
	}, [isOpen]);

	useEffect(() => {
		const handleClickOutside = (event) => {
			if(projectFieldRef.current && !projectFieldRef.current.contains(event.target)) {
				setIsProjectPopoverOpen(false);
			}
		};

		document.addEventListener("mousedown", handleClickOutside);
		return () => {
			document.removeEventListener("mousedown", handleClickOutside);
		};
	}, []);

	useEffect(() => {
		if(error && isProjectPopoverOpen) toast.error(error.response?.data?.message || t("submit.loadError"));
	}, [error, isProjectPopoverOpen, t]);

	const openProjectPopover = () => setIsProjectPopoverOpen(true);

	const handleSelectProject = (project) => {
		setProjectId(project.id);
		setIsProjectPopoverOpen(false);
	};

	const submitProject = async () => {
		if(submitting) return;
		if(!selectedProject) {
			toast.error(t("submit.selectFirst"));
			return;
		}

		setSubmitting(true);
		
		try {
			const response = await apiFetch(`/mod-jams/${jam.slug}/submissions`, {
				method: "POST",
				headers: {
					"Content-Type": "application/json",
				},
				body: JSON.stringify({ project_id: projectId }),
			});

			const data = await response.json().catch(() => ({}));
			if(!response.ok) {
				throw new Error(data?.message || t("submit.submitError"));
			}

			toast.success(t("submit.success"));
			onRequestClose();
			router.refresh();
		} catch (error) {
			toast.error(error.message);
		} finally {
			setSubmitting(false);
		}
	};

	return (
		<Modal closeTimeoutMS={150} isOpen={isOpen} onRequestClose={onRequestClose} className="modal active" overlayClassName="modal-overlay">
			<div className="modal-window">
				<div className="modal-window__header">
					<h2 className="modal-window__title">{t("submit.title")}</h2>

					<button className="icon-button modal-window__close" type="button" onClick={onRequestClose} aria-label={t("creation.close")}>
						<svg className="icon icon--cross" height="24" width="24">
							<path fillRule="evenodd" clipRule="evenodd" d="M5.293 5.293a1 1 0 0 1 1.414 0L12 10.586l5.293-5.293a1 1 0 0 1 1.414 1.414L13.414 12l5.293 5.293a1 1 0 0 1-1.414 1.414L12 13.414l-5.293 5.293a1 1 0 0 1-1.414-1.414L10.586 12 5.293 6.707a1 1 0 0 1 0-1.414Z"></path>
						</svg>
					</button>
				</div>

				<div className="modal-window__content">
					{!authToken ? (
						<p>{t("submit.loginHint")}</p>
					) : currentUserSubmission ? (
						<div className="mod-jam-submit-panel">
							<p>{t("submit.alreadySubmitted")}</p>
							
							{currentUserSubmission.project?.title && (
								<Link className="mod-jam-submitted-project" href={getProjectPath({ ...currentUserSubmission.project, project_type: "mod" })}>
									<img src={currentUserSubmission.project.icon_url || "/images/no-project-icon.svg"} alt="" width="32" height="32" loading="lazy" />
									
									<strong>{currentUserSubmission.project.title}</strong>
								</Link>
							)}
						</div>
					) : (
						<div className="mod-jam-submit-panel">
							<p>{t("submit.chooseHint")}</p>

							<div className="field field--default mod-jam-project-picker" ref={projectFieldRef}>
								<label className="field__wrapper">
									<span className="field__wrapper-body">
										<input
											type="text"
											className="text-input"
											value={selectedProject?.title || ""}
											onClick={openProjectPopover}
											onFocus={() => {
												if(!isProjectPopoverOpen) {
													openProjectPopover();
												}
											}}
											placeholder={isLoading ? t("submit.loading") : t("submit.placeholder")}
											readOnly
											disabled={isLoading}
											style={{ cursor: "pointer" }}
										/>
									</span>
								</label>

								{isProjectPopoverOpen && (
									<div className="popover mod-jam-project-picker__popover">
										<div className="context-list" data-scrollable>
											{isLoading ? (
												<div className="context-list-option">
													<div className="context-list-option__label">{t("submit.loading")}</div>
												</div>
											) : projects.length === 0 ? (
												<div className="context-list-option">
													<div className="context-list-option__label">{t("submit.emptyProjects")}</div>
												</div>
											) : (
												projects.map((project) => (
													<div key={project.id} className={`context-list-option ${String(projectId) === String(project.id) ? "context-list-option--selected" : ""}`} style={{ "--press-duration": "140ms" }} onClick={() => handleSelectProject(project)}>
														<div className="context-list-option__label" style={{ display: "flex", alignItems: "center", gap: "10px" }}>
															<img
																src={project.icon_url || "/images/no-project-icon.svg"}
																alt=""
																width="24"
																height="24"
																style={{ width: "24px", height: "24px", borderRadius: "8px", objectFit: "cover", flexShrink: 0 }}
																loading="lazy"
															/>

															<strong>{project.title}</strong>
														</div>
													</div>
												))
											)}
										</div>
									</div>
								)}
							</div>

							<div style={{ display: "flex", justifyContent: "flex-end", gap: "10px", marginTop: "16px" }}>
								<button className="button button--size-m button--type-primary" type="button" disabled={submitting || !selectedProject} onClick={submitProject}>
									{t("submit.action")}
								</button>
							</div>
						</div>
					)}
				</div>
			</div>
		</Modal>
	);
}