"use client";

import { Check, ChevronDown, Monitor, Moon, Sun } from 'lucide-react';
import { useEffect, useRef, useState } from 'react';

function resolveTheme(preference) {
    if(preference === 'light' || preference === 'dark') {
        return preference;
    }

    if(typeof window !== 'undefined' && window.matchMedia('(prefers-color-scheme: light)').matches) {
        return 'light';
    }

    return 'dark';
}

function applyTheme(preference) {
    const resolved = resolveTheme(preference);
    const body = document.body;
    body.classList.remove('theme-light', 'theme-dark');
    body.classList.add(`theme-${resolved}`);
}

function writeCookie(value) {
    const maxAge = 60 * 60 * 24 * 365;
    document.cookie = `theme-preference=${value}; Path=/; Max-Age=${maxAge}; SameSite=Lax`;
}

export default function ThemeSelect({ initialTheme = 'system' }) {
    const [theme, setTheme] = useState(initialTheme);
    const [isOpen, setIsOpen] = useState(false);
    const rootRef = useRef(null);

    useEffect(() => {
        applyTheme(theme);

        if(theme !== 'system') {
            return;
        }

        const media = window.matchMedia('(prefers-color-scheme: light)');
        function onSystemChange() {
            applyTheme('system');
        }

        media.addEventListener('change', onSystemChange);
        return () => media.removeEventListener('change', onSystemChange);
    }, [theme]);

    useEffect(() => {
        function onPointerDown(event) {
            if(rootRef.current && !rootRef.current.contains(event.target)) {
                setIsOpen(false);
            }
        }

        function onKeyDown(event) {
            if(event.key === 'Escape') {
                setIsOpen(false);
            }
        }

        document.addEventListener('pointerdown', onPointerDown);
        document.addEventListener('keydown', onKeyDown);

        return () => {
            document.removeEventListener('pointerdown', onPointerDown);
            document.removeEventListener('keydown', onKeyDown);
        };
    }, []);

    function selectTheme(value) {
        setTheme(value);
        applyTheme(value);
        writeCookie(value);
        setIsOpen(false);
    }

    const options = [
        { value: 'system', label: 'Auto', icon: Monitor },
        { value: 'light', label: 'Light', icon: Sun },
        { value: 'dark', label: 'Dark', icon: Moon },
    ];
    const current = options.find((option) => option.value === theme) || options[0];
    const Icon = current.icon;

    return (
        <div className="theme-select-wrap" ref={rootRef}>
            <button className="theme-trigger" type="button" onClick={() => setIsOpen((value) => !value)} aria-haspopup="menu" aria-expanded={isOpen}>
                <Icon size={16} />

                <span>{current.label}</span>

                <ChevronDown className={`theme-trigger-chevron ${isOpen ? 'rotate' : ''}`} size={16} />
            </button>

            {isOpen ? (
                <div className="theme-popover" role="menu">
                    {options.map((option) => {
                        const OptionIcon = option.icon;
                        const isSelected = option.value === theme;

                        return (
                            <button key={option.value} className={`theme-option ${isSelected ? 'is-selected' : ''}`} type="button" role="menuitemradio" aria-checked={isSelected} onClick={() => selectTheme(option.value)}>
                                <OptionIcon size={16} />

                                <span>{option.label}</span>

                                {isSelected ? <Check className="theme-option-check" size={16} /> : null}
                            </button>
                        );
                    })}
                </div>
            ) : null}
        </div>
    );
}