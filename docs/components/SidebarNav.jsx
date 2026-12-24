"use client";

import Link from 'next/link';
import { BookOpen, ChevronDown, Box, Package, Star, Tags, Users } from 'lucide-react';
import { usePathname } from 'next/navigation';
import { useEffect, useMemo, useState } from 'react';

import { buildDocsTree } from '@/lib/navigation';

const STORAGE_KEY = 'modifold-docs-open-groups';

const segmentIcons = {
    launcher: Package,
    projects: Box,
    tags: Tags,
    users: Users,
};

function getNodeIcon(node) {
    return segmentIcons[node.segment] || BookOpen;
}

function getShortMethod(method) {
    if(!method) {
        return null;
    }

    if(method === 'DELETE') {
        return 'DEL';
    }

    return method;
}

function collectAncestors(pathname) {
    const clean = pathname.replace(/^\//, '');
    if(!clean) {
        return [];
    }

    const segments = clean.split('/');
    const keys = [];
    for(let i = 0; i < segments.length - 1; i++) {
        keys.push(segments.slice(0, i + 1).join('/'));
    }

    return keys;
}

function TreeNode({ node, activeHref, onNavigate, openKeys, onToggle, depth, siblingKeys, parentKey }) {
    const isActive = activeHref === node.href;
    const hasChildren = node.children.length > 0;
    const isOpen = openKeys.has(node.key);
    const Icon = getNodeIcon(node);
    const shortMethod = getShortMethod(node.method);

    if(!hasChildren) {
        return (
            <li>
                <Link href={node.href} className={isActive ? 'is-active' : ''} title={node.label} onClick={(event) => onNavigate(event, node.href)}>
                    <Icon className="sidebar-link-icon" size={20} />

                    <span className="sidebar-label">{node.label}</span>

                    {shortMethod ? (
                        <span className={`sidebar-method method-${node.method.toLowerCase()}`}>{shortMethod}</span>
                    ) : null}
                </Link>
            </li>
        );
    }

    return (
        <li>
            <button className={`sidebar-toggle ${isOpen ? 'is-open' : ''}`} onClick={() => onToggle(node.key, parentKey, siblingKeys)} type="button" title={node.label} aria-expanded={isOpen}>
                <span className="sidebar-toggle-main">
                    <Icon className="sidebar-link-icon" size={20} />

                    <span className="sidebar-label">{node.label}</span>
                </span>

                <ChevronDown className="sidebar-chevron" size={18} />
            </button>

            <div className={`sidebar-collapse ${isOpen ? 'is-open' : ''}`} aria-hidden={!isOpen} inert={!isOpen}>
                <div className="sidebar-collapse__inner">
                    <ul className={`sidebar-tree depth-${depth + 1}`}>
                        {node.children.map((child) => (
                            <TreeNode
                                key={child.key}
                                node={child}
                                activeHref={activeHref}
                                onNavigate={onNavigate}
                                openKeys={openKeys}
                                onToggle={onToggle}
                                depth={depth + 1}
                                siblingKeys={node.children.map((item) => item.key)}
                                parentKey={node.key}
                            />
                        ))}
                    </ul>
                </div>
            </div>
        </li>
    );
}

export default function SidebarNav({ docs, defaultOpenKeys = [] }) {
    const pathname = usePathname();
    const tree = useMemo(() => buildDocsTree(docs), [docs]);
    const [pendingHref, setPendingHref] = useState(null);
    const [hasHydrated, setHasHydrated] = useState(false);
    const activeHref = pendingHref ?? pathname;
    const [openKeys, setOpenKeys] = useState(() => {
        const ancestors = collectAncestors(pathname);
        return new Set(ancestors.length > 0 ? ancestors : defaultOpenKeys);
    });

    useEffect(() => {
        setPendingHref(null);
    }, [pathname]);

    useEffect(() => {
        const auto = collectAncestors(pathname);
        let stored = null;

        try {
            const raw = window.localStorage.getItem(STORAGE_KEY);
            if(raw) {
                const parsed = JSON.parse(raw);
                if(Array.isArray(parsed)) {
                    stored = parsed;
                }
            }
        } catch {
            stored = null;
        }

        setOpenKeys((prev) => {
            const base = stored ?? [...prev];
            return new Set([...base, ...auto]);
        });
        setHasHydrated(true);
    }, []);

    useEffect(() => {
        if(!hasHydrated) {
            return;
        }

        try {
            window.localStorage.setItem(STORAGE_KEY, JSON.stringify([...openKeys]));
        } catch {
            // ignore storage errors
        }
    }, [openKeys, hasHydrated]);

    useEffect(() => {
        const auto = collectAncestors(pathname);
        if(auto.length === 0) {
            return;
        }

        setOpenKeys((prev) => {
            if(auto.every((key) => prev.has(key))) {
                return prev;
            }

            return new Set([...prev, ...auto]);
        });
    }, [pathname]);

    function handleLinkClick(event, href) {
        if(event.metaKey || event.ctrlKey || event.shiftKey || event.altKey || event.button !== 0) {
            return;
        }

        if(href !== pathname) {
            setPendingHref(href);
        }
    }

    function toggle(key, _parentKey, siblingKeys) {
        setOpenKeys((prev) => {
            const next = new Set(prev);
            const isOpen = next.has(key);

            if(isOpen) {
                for(const value of [...next]) {
                    if(value === key || value.startsWith(`${key}/`)) {
                        next.delete(value);
                    }
                }

                return next;
            }

            for(const sibling of siblingKeys) {
                if(sibling === key) {
                    continue;
                }

                for(const value of [...next]) {
                    if(value === sibling || value.startsWith(`${sibling}/`)) {
                        next.delete(value);
                    }
                }
            }

            next.add(key);
            return next;
        });
    }

    const homeActive = activeHref === '/';

    return (
        <nav aria-label="Documentation navigation">
            <p className="section-title">Navigation</p>
            <ul className="sidebar-tree depth-0">
                <li>
                    <Link href="/" className={homeActive ? 'is-active' : ''} onClick={(event) => handleLinkClick(event, '/')}>
                        <Star className={homeActive ? 'sidebar-link-icon is-active-icon' : 'sidebar-link-icon'} size={20} />

                        <span className="sidebar-label">Home</span>
                    </Link>
                </li>

                {tree.map((node) => (
                    <TreeNode
                        key={node.key}
                        node={node}
                        activeHref={activeHref}
                        onNavigate={handleLinkClick}
                        openKeys={openKeys}
                        onToggle={toggle}
                        depth={0}
                        siblingKeys={tree.map((item) => item.key)}
                        parentKey=""
                    />
                ))}
            </ul>

            <p className="sidebar-footer">
                <span>
                    Powered by <a href="https://modifold.com" target="_blank" rel="noreferrer">Modifold</a>
                </span>

                <a href="https://github.com/modifold/code/tree/main/docs" target="_blank" rel="noreferrer">
                    Open-source on GitHub
                </a>
            </p>
        </nav>
    );
}