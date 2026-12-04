const slugify = require("slugify");
const { db } = require("../config/db");

const normalizeSlugInput = (value, { maxLength = 30 } = {}) => String(value ?? "").toLowerCase().replace(/[^a-z0-9-]/g, "").slice(0, maxLength);

const validateSlug = (value, { minLength = 4, maxLength = 30, allowLegacy = false } = {}) => {
    const normalized = normalizeSlugInput(value, { maxLength });

    if(!normalized) {
        return { valid: false, normalized, reason: "required" };
    }

    if(allowLegacy) {
        return { valid: true, normalized, reason: null };
    }

    if(normalized.length < minLength) {
        return { valid: false, normalized, reason: "too_short" };
    }

    if(normalized.length > maxLength) {
        return { valid: false, normalized, reason: "too_long" };
    }

    if(normalized.includes("modifold")) {
        return { valid: false, normalized, reason: "reserved_word" };
    }

    if(normalized.endsWith("-")) {
        return { valid: false, normalized, reason: "trailing_hyphen" };
    }

    if(normalized.startsWith("-")) {
        return { valid: false, normalized, reason: "leading_hyphen" };
    }

    if(!/^[a-z0-9]+(?:-[a-z0-9]+)*$/.test(normalized)) {
        return { valid: false, normalized, reason: "invalid_format" };
    }

    return { valid: true, normalized, reason: null };
};

const getSlugValidationMessage = (reason) => {
    switch(reason) {
    case "required":
        return "Slug is required";
    case "too_short":
        return "Slug must be at least 4 characters";
    case "too_long":
        return "Slug must be 30 characters or fewer";
    case "reserved_word":
        return 'Slug cannot contain "modifold"';
    case "trailing_hyphen":
        return "Slug cannot end with a hyphen";
    case "leading_hyphen":
        return "Slug cannot start with a hyphen";
    case "invalid_format":
    default:
        return "Slug can contain only English letters, numbers, and single hyphens between words";
    }
};

const generateRandomSlug = () => Array.from({ length: 10 }, () => {
    const chars = "abcdefghijklmnopqrstuvwxyz0123456789";
    return chars.charAt(Math.floor(Math.random() * chars.length));
}).join("");

const buildSlugBase = (value) => {
    const baseSlug = slugify(value, { lower: true });
    if(baseSlug) {
        return { baseSlug, useRandomFallback: false };
    }

    return { baseSlug: generateRandomSlug(), useRandomFallback: true };
};

async function createUniqueSlug(value, fallbackId = null) {
    const { baseSlug, useRandomFallback } = buildSlugBase(value);
    let slug = baseSlug;
    let attempts = 0;
    const maxAttempts = 10;

    while(attempts < maxAttempts) {
        const [existingSlug] = await db.query("SELECT id FROM users WHERE slug = ? LIMIT 1", [slug]);

        if(existingSlug.length === 0) {
            return slug;
        }

        if(useRandomFallback) {
            slug = generateRandomSlug();
        } else {
            const randomNum = Math.floor(Math.random() * 10000) + 1;
            slug = `${baseSlug}-${randomNum}`;
        }

        attempts++;
    }

    if(fallbackId) {
        const fallbackSlug = `id${fallbackId}`;
        const [existingFallbackSlug] = await db.query("SELECT id FROM users WHERE slug = ? LIMIT 1", [fallbackSlug]);
        if(existingFallbackSlug.length === 0) {
            return fallbackSlug;
        }
    }

    return generateRandomSlug();
}

module.exports = {
    createUniqueSlug,
    buildSlugBase,
    generateRandomSlug,
    normalizeSlugInput,
    validateSlug,
    getSlugValidationMessage,
};