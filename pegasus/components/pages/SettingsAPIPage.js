"use client";
import { apiClient } from "@/utils/api/client";
import { useQuery, useQueryClient } from "@tanstack/react-query";

import ContentTable from "@/components/ui/ContentTable";
import { useState, useEffect } from "react";
import { useAuth } from "../providers/AuthProvider";
import { toast } from "react-toastify";
import "react-toastify/dist/ReactToastify.css";
import { useTranslations } from "next-intl";
import CreateApiTokenModal from "../../modal/CreateApiTokenModal";
import ConfirmModal from "@/modal/ConfirmModal";

export default function SettingsAPIPage({ initialViewerId, initialTokens = null }) {
    const t = useTranslations("SettingsAPIPage");
    const { user } = useAuth();

    const [newToken, setNewToken] = useState(null);
    const [form, setForm] = useState({
        name: "",
        duration: "1m",
    });
    const [isCreatingToken, setIsCreatingToken] = useState(false);
    const [isCreateModalOpen, setIsCreateModalOpen] = useState(false);
    const [tokenPendingRevoke, setTokenPendingRevoke] = useState(null);
    const [isRevokingToken, setIsRevokingToken] = useState(false);

    const queryClient = useQueryClient();
    const queryKey = ["api-tokens", user?.id];
    const { data: tokens = [], isLoading: isTokensLoading, error } = useQuery({
        queryKey,
        queryFn: async ({ signal }) => {
            const response = await apiClient.get("/api-tokens", { signal });
            return response.data.tokens || [];
        },
        enabled: Boolean(user?.id),
        initialData: user?.id === initialViewerId ? initialTokens ?? undefined : undefined,
    });

    useEffect(() => {
        if(error) toast.error(t("errors.loadTokens"));
    }, [error, t]);

    const handleInputChange = (e) => {
        const { name, value } = e.target;
        setForm((prev) => ({ ...prev, [name]: value }));
    };

    const handleSelectDuration = (val) => {
        setForm((prev) => ({ ...prev, duration: val }));
    };

    const handleCreateToken = async (e) => {
        e.preventDefault();
        if(!form.name.trim()) {
            toast.error(t("errors.tokenNameRequired"));
            return;
        }

        try {
            setIsCreatingToken(true);
            const res = await apiClient.post(`/api-tokens`, form, {});

            setNewToken(res.data);
            toast.success(t("success.created"));
            setIsCreateModalOpen(false);
            setForm({ name: "", duration: "1m" });
            await queryClient.invalidateQueries({ queryKey });
        } catch (err) {
            toast.error(err.response?.data?.message || t("errors.createToken"));
        } finally {
            setIsCreatingToken(false);
        }
    };

    const handleCopyToken = () => {
        if(newToken?.token) {
            navigator.clipboard.writeText(newToken.token);
            toast.success(t("success.copied"));
        }
    };

    const handleRevokeToken = async () => {
        if(!tokenPendingRevoke) {
            return;
        }

        try {
            setIsRevokingToken(true);
            await apiClient.delete(`/api-tokens/${tokenPendingRevoke.id}`, {});

            toast.success(t("success.revoked"));
            setTokenPendingRevoke(null);
            await queryClient.invalidateQueries({ queryKey });
        } catch (err) {
            toast.error(t("errors.revokeToken"));
        } finally {
            setIsRevokingToken(false);
        }
    };

    if(!user) {
        return null;
    }

    return (
        <>
            <div>
                <div className="settings-wrapper blog-settings">
                    <div className="blog-settings__body">
                        <div style={{ display: "flex", alignItems: "center", justifyContent: "space-between", marginBottom: "12px" }}>
                            <p className="blog-settings__field-title" style={{ marginBottom: "0" }}>{t("title")}</p>
                            
                            <button type="button" className="button button--size-m button--type-primary button--active-transform button--with-icon" onClick={() => setIsCreateModalOpen(true)}>
                                <svg xmlns="http://www.w3.org/2000/svg" width="24" height="24" viewBox="0 0 24 24" fill="none" stroke="currentColor" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round" aria-hidden="true">
                                    <path d="M5 12h14"/>
                                    <path d="M12 5v14"/>
                                </svg>

                                {t("createToken")}
                            </button>
                        </div>

                        <p>{t("description")}</p>

                        {newToken && (
                            <div className="new-token-alert">
                                <h3>{t("newTokenTitle")}</h3>
                                
                                <div className="token-display">
                                    <code>{newToken.token}</code>

                                    <button onClick={handleCopyToken} className="button button--size-s button--type-primary">
                                        {t("copy")}
                                    </button>
                                </div>

                                <p style={{ marginBottom: "8px" }}>
                                    <strong>{t("importantLabel")}</strong> {t("importantBody")}
                                </p>

                                <p>
                                    {t("expiresLabel")} {newToken.expires_at ? new Date(newToken.expires_at).toLocaleString() : t("never")}
                                </p>
                            </div>
                        )}

                        <div className="api-docs-link">
                            <p>
                                {t("docsPrompt")} {" "}
                                <a href="https://docs.modifold.com/" target="_blank">
                                    {t("docsLink")}
                                </a>
                            </p>
                        </div>
                    </div>
                </div>

                <div className="tokens-list">
                    <p className="blog-settings__field-title">{t("tokensTitle")}</p>

                    {isTokensLoading ? (
                        <p>{t("loadingTokens")}</p>
                    ) : tokens.length === 0 ? (
                        <p>{t("noTokens")}</p>
                    ) : (
                        <ContentTable className="tokens-table" viewportProps={{ role: "region", "aria-label": t("tokensTitle") }}>
                            <thead>
                                <tr>
                                    <th>{t("table.name")}</th>
                                    <th>{t("table.token")}</th>
                                    <th>{t("table.created")}</th>
                                    <th>{t("table.expires")}</th>
                                    <th></th>
                                </tr>
                            </thead>

                            <tbody>
                                {tokens.map((token) => (
                                    <tr key={token.id}>
                                        <td>{token.name}</td>
                                        <td>
                                            <code>{token.token}</code>
                                        </td>
                                        <td>{new Date(token.created_at).toLocaleDateString()}</td>
                                        <td>
                                            {token.expires_at ? new Date(token.expires_at).toLocaleDateString() : t("never")}
                                        </td>
                                        <td>
                                            <button onClick={() => setTokenPendingRevoke(token)} className="button button--size-s button--type-danger" disabled={isRevokingToken}>
                                                {t("revoke")}
                                            </button>
                                        </td>
                                    </tr>
                                ))}
                            </tbody>
                        </ContentTable>
                    )}
                </div>
            </div>

            <CreateApiTokenModal isOpen={isCreateModalOpen} onRequestClose={() => setIsCreateModalOpen(false)} form={form} onInputChange={handleInputChange} onSelectDuration={handleSelectDuration} onSubmit={handleCreateToken} isCreatingToken={isCreatingToken} />
            <ConfirmModal
                isOpen={Boolean(tokenPendingRevoke)}
                title={t("confirmRevokeTitle")}
                description={t("confirmRevoke")}
                confirmLabel={isRevokingToken ? t("revoking") : t("revoke")}
                cancelLabel={t("cancel")}
                isLoading={isRevokingToken}
                onConfirm={handleRevokeToken}
                onRequestClose={() => {
                    if(!isRevokingToken) {
                        setTokenPendingRevoke(null);
                    }
                }}
            />
        </>
    );
}