"use client";

import React, { useEffect, useId, useRef, useState } from "react";

let mermaidPromise;

function getMermaid() {
    mermaidPromise ||= import("mermaid").then((module) => {
        const mermaid = module.default ?? module;
        mermaid.initialize({ startOnLoad: false, securityLevel: "strict" });
        return mermaid;
    }).catch((error) => {
        mermaidPromise = undefined;
        throw error;
    });
    
    return mermaidPromise;
}

export default function MermaidDiagram({ code }) {
    const containerRef = useRef(null);
    const [error, setError] = useState(null);
    const diagramId = useId().replace(/:/g, "-");

    useEffect(() => {
        let isActive = true;
        const container = containerRef.current;
        if(!container) return;
        container.replaceChildren();
        setError(null);

        const renderDiagram = async () => {
            try {
                const mermaid = await getMermaid();
                if(!isActive) return;
                const { svg, bindFunctions } = await mermaid.render(`mermaid-${diagramId}`, code);

                if(!isActive) {
                    return;
                }

                container.innerHTML = svg;
                if(typeof bindFunctions === "function") {
                    bindFunctions(container);
                }
            } catch (err) {
                if(isActive) {
                    setError(err?.message || "Failed to render diagram.");
                }
            }
        };

        if(code?.trim()) {
            renderDiagram();
        }

        return () => {
            isActive = false;
            container.replaceChildren();
        };
    }, [code, diagramId]);

    return (
        <div className="markdown-mermaid" data-mermaid>
            <div ref={containerRef} aria-live="polite" />
            
            {error ? (
                <pre className="markdown-mermaid__error">
                    <code>{error}</code>
                </pre>
            ) : null}
        </div>
    );
}