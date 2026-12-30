"use client";

import { Component, createRef } from "react";

const easing = "cubic-bezier(.23, 1, .32, 1)";
const panelParts = ":scope > .modal-window__header > :first-child, :scope > .modal-window__content, [data-modal-panel-part]";

export default class DraftPanelWindow extends Component {
	windowRef = createRef();
	animations = new Set();

	componentDidMount() {
		this.reducedMotion = window.matchMedia("(prefers-reduced-motion: reduce)");
		this.reducedMotion.addEventListener("change", this.handleMotionPreference);
	}

	getSnapshotBeforeUpdate(previousProps) {
		const element = this.windowRef.current;
		if((previousProps.motionKey ?? previousProps.isConfirmingDiscard) === (this.props.motionKey ?? this.props.isConfirmingDiscard) || this.reducedMotion.matches || !element?.animate) {
			return null;
		}

		return element.offsetHeight;
	}

	componentDidUpdate(previousProps, _previousState, previousHeight) {
		if(previousHeight === null) {
			return;
		}

		this.cancelAnimations();
		const element = this.windowRef.current;
		const nextHeight = element.offsetHeight;
		const { motionKey, direction, isConfirmingDiscard } = this.props;
		const previousKey = previousProps.motionKey;
		let stepDirection = direction || 1;
		if(direction === undefined && typeof motionKey === "number" && typeof previousKey === "number") {
			stepDirection = Math.sign(motionKey - previousKey);
		} else if(motionKey === undefined) {
			stepDirection = isConfirmingDiscard ? 1 : -1;
		}
		const offset = stepDirection * 14;

		if(previousHeight !== nextHeight) {
			element.setAttribute("data-resizing", "");
			this.heightAnimation = this.animate(element, [
				{ height: `${previousHeight}px` },
				{ height: `${nextHeight}px` },
			], 220, (animation) => {
				if(this.heightAnimation === animation) {
					this.heightAnimation = null;
					element.removeAttribute("data-resizing");
				}
			});
		}

		for(const part of element.querySelectorAll(panelParts)) {
			this.animate(part, [
				{ transform: `translateX(${offset}px)`, opacity: .5, filter: "blur(2px)" },
				{ transform: "translateX(0)", opacity: 1, filter: "blur(0)" },
			], 200);
		}
	}

	componentWillUnmount() {
		this.reducedMotion.removeEventListener("change", this.handleMotionPreference);
		this.cancelAnimations();
	}

	handleMotionPreference = (event) => {
		if(event.matches) {
			this.cancelAnimations();
		}
	};

	animate(element, keyframes, duration, onComplete) {
		const animation = element.animate(keyframes, { duration, easing, fill: "backwards" });
		this.animations.add(animation);
		animation.onfinish = animation.oncancel = () => {
			this.animations.delete(animation);
			onComplete?.(animation);
		};
		return animation;
	}

	cancelAnimations() {
		for(const animation of this.animations) {
			animation.cancel();
		}
		this.animations.clear();
		this.heightAnimation = null;
		this.windowRef.current?.removeAttribute("data-resizing");
	}

	render() {
		const { children, className, baseClassName = "modal-window", onKeyDownCapture } = this.props;
		return (
			<div ref={this.windowRef} className={className ? `${baseClassName} ${className}` : baseClassName} onKeyDownCapture={onKeyDownCapture}>
				{children}
			</div>
		);
	}
}