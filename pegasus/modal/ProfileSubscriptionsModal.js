"use client";
import { apiClient } from "@/utils/api/client";

import { useEffect, useMemo, useRef } from "react";
import Link from "@/components/ui/AppLink";
import { useInfiniteQuery } from "@tanstack/react-query";
import { useAuth } from "@/components/providers/AuthProvider";
import Modal from "@/components/ui/AppModal";
import { toast } from "react-toastify";
import { useTranslations } from "next-intl";
import UserName from "@/components/ui/UserName";

const FOLLOW_LIST_LIMIT = 15;

export default function ProfileSubscriptionsModal({ isOpen, onRequestClose, username, type }) {
    const t = useTranslations("ProfilePage");
    const scrollContainerRef = useRef(null);
    const sentinelRef = useRef(null);
    const { user } = useAuth();
    const modalType = type === "subscriptions" ? "subscriptions" : "subscribers";
    const { data, isPending, isFetching, isFetchingNextPage, fetchNextPage, hasNextPage, isError } = useInfiniteQuery({
        queryKey: ["profile", "follows", username, modalType, user?.id],
        queryFn: async ({ pageParam, signal }) => {
            const { data } = await apiClient.get(`/users/${encodeURIComponent(username)}/follows`, {
                params: { type: modalType, limit: FOLLOW_LIST_LIMIT, offset: pageParam },
                signal,
            });
            return { users: Array.isArray(data?.users) ? data.users : [], pagination: data?.pagination || {} };
        },
        initialPageParam: 0,
        getNextPageParam: (page, _pages, offset) => {
            if(!page.pagination.hasMore) return undefined;
            const next = page.pagination.nextOffset ?? offset + page.users.length;
            return next > offset ? next : undefined;
        },
        enabled: Boolean(isOpen && username),
    });
    const users = useMemo(() => {
        const entries = data?.pages.flatMap((page) => page.users) || [];
        return [...new Map(entries.map((item) => [item.id, item])).values()];
    }, [data]);

    useEffect(() => {
        if(isOpen && isError) toast.error(t("errors.loadingFollowList"));
    }, [isOpen, isError, t]);

    useEffect(() => {
        const root = scrollContainerRef.current;
        const target = sentinelRef.current;
        if(!isOpen || !hasNextPage || isFetching || isError || !root || !target) return;

        const observer = new IntersectionObserver(([entry]) => {
            if(entry?.isIntersecting) fetchNextPage({ cancelRefetch: false });
        }, { root, rootMargin: "0px 0px 180px 0px", threshold: 0.1 });

        observer.observe(target);
        return () => observer.disconnect();
    }, [isOpen, hasNextPage, isFetching, isError, fetchNextPage, users.length]);

    const title = modalType === "subscriptions" ? t("followersModal.subscriptionsTitle") : t("followersModal.subscribersTitle");

    return (
        <Modal closeTimeoutMS={150} isOpen={isOpen} contentLabel={title} onRequestClose={onRequestClose} className="modal active" overlayClassName="modal-overlay">
            <div className="modal-window">
                <div className="modal-window__header">
                    <div className="modal-window__title">{title}</div>

                    <button className="icon-button modal-window__close" type="button" onClick={onRequestClose} aria-label={t("close")}>
                        <svg className="icon icon--cross" height="24" width="24">
                            <path fillRule="evenodd" clipRule="evenodd" d="M5.293 5.293a1 1 0 0 1 1.414 0L12 10.586l5.293-5.293a1 1 0 0 1 1.414 1.414L13.414 12l5.293 5.293a1 1 0 0 1-1.414 1.414L12 13.414l-5.293 5.293a1 1 0 0 1-1.414-1.414L10.586 12 5.293 6.707a1 1 0 0 1 0-1.414Z" />
                        </svg>
                    </button>
                </div>

                <div ref={scrollContainerRef} className="scrollable modal-window__content">
                    <div className="subsite-list will-be-animated">
                        <div className="infinite-list">
                            {users.map((item) => (
                                <Link key={item.id} className="subsite-list__item" href={`/user/${item.slug}`}>
                                    <div className="andropov-media andropov-media--rounded andropov-media--bordered andropov-media--has-preview andropov-image" style={{ aspectRatio: "1 / 1", width: "36px", height: "36px", maxWidth: "none" }}>
                                        <picture>
                                            <img src={item.avatar || "https://cdn.modifold.com/default_avatar.png"} alt="" loading="lazy" />
                                        </picture>
                                    </div>

                                    <div className="subsite-list__name">
                                        <UserName user={item} />
                                    </div>
                                </Link>
                            ))}

                            {isPending && !isError && (
                                <div className="profile-followers-modal__state">
                                    {t("followersModal.loading")}
                                </div>
                            )}

                            {(!isPending || isError) && users.length === 0 && (
                                <div className="profile-followers-modal__state">
                                    {t("followersModal.empty")}
                                </div>
                            )}

                            {!isPending && !isError && users.length > 0 && isFetchingNextPage && (
                                <div className="profile-followers-modal__state profile-followers-modal__state--loading-more">
                                    {t("followersModal.loadingMore")}
                                </div>
                            )}

                            <div ref={sentinelRef} className="profile-followers-modal__sentinel" aria-hidden="true" />
                        </div>
                    </div>
                </div>
            </div>
        </Modal>
    );
}