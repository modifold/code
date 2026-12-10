"use client";
import { apiClient } from "@/utils/api/client";

import { useState, useEffect, useRef } from "react";
import { useAuth } from "../providers/AuthProvider";
import { toast } from "react-toastify";
import "react-toastify/dist/ReactToastify.css";
import { useTranslations } from "next-intl";
import UnsavedChangesBar from "@/components/ui/UnsavedChangesBar";
import SettingsSlugField from "@/components/ui/SettingsSlugField";
import { containsEmoji } from "@/utils/slug";
import useSlugAvailability from "@/utils/useSlugAvailability";

import AuthorSupportSettings from "@/components/ui/AuthorSupportSettings";

const getEmptySocialLinks = () => ({
    youtube: "",
    telegram: "",
    x: "",
    discord: "",
});

const getInitialFormData = (user) => ({
    username: user?.username || "",
    slug: user?.slug || "",
    description: user?.description || "",
    social_links: { ...getEmptySocialLinks(), ...user?.social_links },
});

const getSettingsSnapshot = (data) => ({
    username: (data?.username || "").trim(),
    slug: data?.slug || "",
    description: data?.description || "",
    social_links: {
        youtube: (data?.social_links?.youtube || "").trim(),
        telegram: (data?.social_links?.telegram || "").trim(),
        x: (data?.social_links?.x || "").trim(),
        discord: (data?.social_links?.discord || "").trim(),
    },
});

const areSnapshotsEqual = (a, b) => JSON.stringify(a) === JSON.stringify(b);

export default function SettingsBlogPage({ initialUser = null }) {
    const t = useTranslations("SettingsBlogPage");
	const tCommon = useTranslations("Common");
    const { isLoggedIn, user, setUser } = useAuth();
    const effectiveUser = user || initialUser;

    const [formData, setFormData] = useState(() => getInitialFormData(effectiveUser));
    const [savedSettings, setSavedSettings] = useState(() => getSettingsSnapshot(getInitialFormData(effectiveUser)));
    const [isSaving, setIsSaving] = useState(false);
	const syncedProfile = useRef(null);
	const slugAvailability = useSlugAvailability({
		value: formData.slug,
		savedSlug: savedSettings.slug,
		endpoint: "/users/slug-availability",
		enabled: isLoggedIn,
	});
	const isDirty = !areSnapshotsEqual(getSettingsSnapshot(formData), savedSettings);

    useEffect(() => {
        if(!effectiveUser) {
            return;
        }

		const nextForm = getInitialFormData(effectiveUser);
		const nextSnapshot = getSettingsSnapshot(nextForm);
		if(syncedProfile.current?.id === effectiveUser.id && areSnapshotsEqual(syncedProfile.current.settings, nextSnapshot)) {
			return;
		}

		syncedProfile.current = { id: effectiveUser.id, settings: nextSnapshot };
        setFormData(nextForm);
        setSavedSettings(nextSnapshot);
    }, [effectiveUser]);

    const handleInputChange = (e) => {
        const { name, value } = e.target;
        if(name.startsWith("social_links.")) {
            const socialKey = name.split(".")[1];
            setFormData((prev) => ({
                ...prev,
                social_links: { ...prev.social_links, [socialKey]: value },
            }));
        } else {
            setFormData((prev) => ({ ...prev, [name]: value }));
        }
    };

    const handleSubmit = async (e) => {
        if(e) {
            e.preventDefault();
        }

        if(!isLoggedIn || !isDirty || isSaving || slugAvailability.blocksSave) {
            return;
        }
		if(containsEmoji(formData.username)) {
			toast.error(tCommon("nameEmoji"));
			return;
		}

        const data = new FormData();
        data.append("username", formData.username);
		if(slugAvailability.valueToSave !== undefined) {
			data.append("slug", slugAvailability.valueToSave);
		}

        data.append("description", formData.description);
        data.append("social_links", JSON.stringify(formData.social_links));

        try {
            setIsSaving(true);
            const res = await apiClient.put(`/users/me`, data, {});

            setUser((prev) => ({ ...prev, ...res.data }));
            setSavedSettings(getSettingsSnapshot(getInitialFormData(res.data)));
            toast.success(t("success"));
        } catch (err) {
			const code = err.response?.data?.code;
			if(code === "slug_taken") {
				slugAvailability.markTaken();
			} else {
				toast.error(code === "name_emoji" ? tCommon("nameEmoji") : t("errors.generic"));
			}
        } finally {
            setIsSaving(false);
        }
    };

    if(!isLoggedIn && !effectiveUser) {
        return null;
    }

    const handleReset = () => {
        setFormData((prev) => ({
            ...prev,
            ...savedSettings,
            social_links: { ...savedSettings.social_links },
        }));
    };

    return (
        <>
            <form className="settings-wrapper blog-settings settings-wrapper--narrow" onSubmit={handleSubmit}>
                <div className="blog-settings__body">
                    <p className="blog-settings__field-title">{t("username")}</p>
                    <div className="field field--default blog-settings__input">
                        <label style={{ marginBottom: "10px" }} className="field__wrapper">
							<input type="text" name="username" value={formData.username} onChange={handleInputChange} placeholder={t("placeholders.username")} className="text-input" maxLength="30" aria-invalid={containsEmoji(formData.username)} aria-describedby={containsEmoji(formData.username) ? "profile-name-error" : undefined} />
                            <div className="counter">{formData.username.length}</div>
                        </label>
						{containsEmoji(formData.username) && <p id="profile-name-error" className="field-error" role="alert">{tCommon("nameEmoji")}</p>}
                    </div>

					<SettingsSlugField
						label={t("slug.label")}
						placeholder={t("slug.placeholder")}
						value={formData.slug}
						onChange={(slug) => setFormData((prev) => ({ ...prev, slug }))}
						disabled={isSaving}
						status={slugAvailability.status}
						reason={slugAvailability.reason}
					/>

                    <p className="blog-settings__field-title">{t("description")}</p>
                    <div className="field field--default textarea blog-settings__input">
                        <label style={{ marginBottom: "10px" }} className="field__wrapper">
                            <textarea name="description" value={formData.description} onChange={handleInputChange} placeholder={t("placeholders.description")} className="autosize textarea__input" style={{ height: "256px" }} />
                        </label>
                    </div>

					<AuthorSupportSettings user={effectiveUser} disabled={!isLoggedIn || isSaving} />

                    <p className="blog-settings__field-title">{t("socialNetworks")}</p>
                    <div className="field field--default blog-settings__input">
                        <label style={{ marginBottom: "10px" }} className="field__wrapper">
                            <input type="text" name="social_links.youtube" value={formData.social_links.youtube} onChange={handleInputChange} placeholder={t("placeholders.youtube")} className="text-input" />
                        </label>
                    </div>

                    <div className="field field--default blog-settings__input">
                        <label style={{ marginBottom: "10px" }} className="field__wrapper">
                            <input type="text" name="social_links.telegram" value={formData.social_links.telegram} onChange={handleInputChange} placeholder={t("placeholders.telegram")} className="text-input" />
                        </label>
                    </div>

                    <div className="field field--default blog-settings__input">
                        <label style={{ marginBottom: "10px" }} className="field__wrapper">
                            <input type="text" name="social_links.x" value={formData.social_links.x} onChange={handleInputChange} placeholder={t("placeholders.x")} className="text-input" />
                        </label>
                    </div>

                    <div className="field field--default blog-settings__input">
                        <label style={{ marginBottom: "10px" }} className="field__wrapper">
                            <input type="text" name="social_links.discord" value={formData.social_links.discord} onChange={handleInputChange} placeholder={t("placeholders.discord")} className="text-input" />
                        </label>
                    </div>

                </div>
            </form>

            <UnsavedChangesBar
                isDirty={isDirty}
                isSaving={isSaving}
				saveDisabled={slugAvailability.blocksSave}
                onSave={handleSubmit}
                onReset={handleReset}
                saveLabel={t("save")}
                resetLabel={t("unsavedBar.reset")}
                message={t("unsavedBar.message")}
            />
        </>
    );
}