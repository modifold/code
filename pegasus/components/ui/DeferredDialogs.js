"use client";

import dynamic from "next/dynamic";
import { useLayoutEffect, useState } from "react";

const loadLogin = () => import("@/modal/LoginModal");
const loadProject = () => import("@/modal/ProjectCreationModal");
const LoginModal = dynamic(loadLogin, { ssr: false });
const ProjectCreationModal = dynamic(loadProject, { ssr: false });
const loadDownload = () => import("@/modal/VersionDownloadDependenciesModal");
const DownloadModal = dynamic(loadDownload, { ssr: false });

function useModalMount(isOpen) {
	const [opened, setOpened] = useState(false);
	useLayoutEffect(() => {
		if(isOpen && !opened) setOpened(true);
	}, [isOpen, opened]);
	return opened || isOpen;
}

export function DeferredLoginModal(props) {
	return useModalMount(props.isOpen) ? <LoginModal {...props} /> : null;
}

export function DeferredProjectCreationModal(props) {
	return useModalMount(props.isOpen) ? <ProjectCreationModal {...props} /> : null;
}

export function preloadLoginModal() {
	void loadLogin().catch(() => undefined);
}

export function DeferredDownloadModal(props) {
	return useModalMount(props.isOpen) ? <DownloadModal {...props} /> : null;
}

export function preloadDownloadModal() {
	void loadDownload().catch(() => undefined);
}