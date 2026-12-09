import {
	AmbientLight, CircleGeometry, Color, DirectionalLight, Group, LatheGeometry, Mesh,
	MeshBasicMaterial, MeshPhysicalMaterial, PerspectiveCamera, PlaneGeometry, PMREMGenerator, Scene, SRGBColorSpace,
	TextureLoader, Vector2, WebGLRenderer,
} from "three";

const fullTurn = Math.PI * 2;
const rotationPerMillisecond = fullTurn / 24000;
const idleVelocity = -rotationPerMillisecond;
const releaseDamping = 165;
const maxDragVelocity = 0.0032;
const introDuration = 1700;
const initialAngle = -0.2;
const faceRadius = 0.915;
const coinSegments = 96;
const dragPixelsPerRadian = 48;

function introAngle(elapsed) {
	const progress = elapsed / introDuration;
	const finalSpeed = introDuration * rotationPerMillisecond;
	return fullTurn * (1 - (1 - progress) ** 3) + finalSpeed * progress ** 2 * (progress - 1);
}

function addFaceGlint(material) {
	const glint = { value: new Vector2() };

	material.onBeforeCompile = (shader) => {
		shader.uniforms.coinGlint = glint;
		shader.fragmentShader = shader.fragmentShader
			.replace("#include <common>", "#include <common>\nuniform vec2 coinGlint;")
			.replace("#include <opaque_fragment>", `
				float distanceToStrip = abs(vMapUv.x - (0.50 - coinGlint.x * 0.59) + (vMapUv.y - 0.50) * 0.12);
				float strip = 1.0 - smoothstep(0.022, 0.16, distanceToStrip);
				float height = 0.52 + coinGlint.x * 0.22;
				float verticalFalloff = 1.0 - 0.55 * smoothstep(0.05, 0.44, abs(vMapUv.y - height));
				float detail = dot(diffuseColor.rgb, vec3(0.2126, 0.7152, 0.0722));
				float strength = mix(0.17, 0.45, smoothstep(0.04, 0.65, detail));
				outgoingLight += vec3(1.0, 0.79, 0.37) * strip * verticalFalloff * strength * coinGlint.y * 0.95;
				#include <opaque_fragment>
			`);
	};

	return glint.value;
}

export async function mountThankmasCoin(container, sources, signal) {
	const loader = new TextureLoader();
	const loadedTextures = await Promise.allSettled(sources.map((source) => loader.loadAsync(source)));
	const textures = loadedTextures.flatMap((result) => result.status === "fulfilled" ? [result.value] : []);
	if(signal.aborted || textures.length !== sources.length) {
		textures.forEach((texture) => texture.dispose());
		return null;
	}

	let renderer;
	try {
		renderer = new WebGLRenderer({ alpha: true, antialias: true });
	} catch {
		textures.forEach((texture) => texture.dispose());
		return null;
	}

	renderer.setPixelRatio(Math.min(window.devicePixelRatio || 1, 2));
	container.append(renderer.domElement);
	const scene = new Scene();
	const camera = new PerspectiveCamera(38, 1, 0.1, 30);
	camera.position.z = 4.7;
	camera.zoom = 1.2;
	const key = new DirectionalLight("#fff1d2", 1.15);
	key.position.set(-2, 3, 5);
	const fill = new DirectionalLight("#ffda8d", 0.55);
	fill.position.set(3, 0.8, -3);
	scene.add(new AmbientLight("#fff1d2", 1), key, fill);

	const studio = new Scene();
	studio.background = new Color("#463726");
	const strip = new Mesh(
		new PlaneGeometry(0.52, 4.2),
		new MeshBasicMaterial({ color: new Color("#ffedc8").multiplyScalar(2.3) }),
	);
	strip.position.set(2.6, 0.4, 2.2);
	strip.lookAt(0, 0.4, 0);
	studio.add(strip);

	const generator = new PMREMGenerator(renderer);
	const reflection = generator.fromScene(studio, 0.03);
	strip.geometry.dispose();
	strip.material.dispose();
	generator.dispose();
	scene.environment = reflection.texture;
	scene.environmentIntensity = 0.62;

	const coin = new Group();
	const edge = new MeshPhysicalMaterial({
		color: "#d49a32",
		roughness: 0.33,
		metalness: 0.85,
		clearcoat: 0.3,
		clearcoatRoughness: 0.24,
	});
	const rimProfile = [
		[faceRadius, -0.091], [0.943, -0.078], [0.96, -0.049],
		[0.96, 0.049], [0.943, 0.078], [faceRadius, 0.091],
	].map(([radius, height]) => new Vector2(radius, height));
	const rim = new Mesh(new LatheGeometry(rimProfile, coinSegments), edge);
	rim.rotation.x = Math.PI / 2;
	coin.add(rim);

	const faceGeometry = new CircleGeometry(faceRadius, coinSegments);
	const faceGlints = [];
	for(const [index, texture] of textures.entries()) {
		texture.colorSpace = SRGBColorSpace;
		// crop to the opaque portion of the source artwork so the bevel meets a solid face
		const artworkScale = 340 / 384;
		texture.repeat.setScalar(artworkScale);
		texture.offset.setScalar((1 - artworkScale) / 2);
		texture.anisotropy = Math.min(renderer.capabilities.getMaxAnisotropy(), 4);
		const material = new MeshPhysicalMaterial({
			map: texture,
			roughness: 0.42,
			metalness: 0.4,
			clearcoat: 0.16,
			clearcoatRoughness: 0.28,
			emissive: "#fff1ce",
			emissiveMap: texture,
			emissiveIntensity: 0.27,
		});
		faceGlints.push(addFaceGlint(material));
		const face = new Mesh(faceGeometry, material);
		face.position.z = index === 0 ? 0.091 : -0.091;
		face.rotation.y = index * Math.PI;
		coin.add(face);
	}

	coin.rotation.set(0.11, initialAngle, 0);
	scene.add(coin);

	let frame = null;
	let previousTime = null;
	let introElapsed = 0;
	let velocity = idleVelocity;
	let dragVelocity = 0;
	let lastDragTime = 0;
	let visible = false;
	let playing = false;
	let held = false;
	let disposed = false;

	function render() {
		if(disposed) return;
		for(const [index, glint] of faceGlints.entries()) {
			const yaw = coin.rotation.y + index * Math.PI;
			glint.set(Math.sin(yaw), Math.max(0, Math.cos(yaw)));
		}
		renderer.render(scene, camera);
	}

	function animate(now) {
		const elapsed = Math.min(Math.max(0, now - previousTime), 50);
		const introStep = Math.min(elapsed, introDuration - introElapsed);
		const introSpin = introAngle(introElapsed + introStep) - introAngle(introElapsed);
		introElapsed += introStep;

		const idleStep = elapsed - introStep;
		const decay = Math.exp(-idleStep / releaseDamping);
		const velocityDifference = velocity - idleVelocity;
		const idleSpin = idleVelocity * idleStep + velocityDifference * releaseDamping * (1 - decay);
		velocity = idleVelocity + velocityDifference * decay;
		coin.rotation.y = (coin.rotation.y - introSpin + idleSpin) % fullTurn;
		render();
		previousTime = now;
		frame = requestAnimationFrame(animate);
	}

	function syncAnimation() {
		const canPlay = visible && playing && !document.hidden;
		if(!disposed && canPlay && !held) {
			if(frame === null) {
				previousTime = performance.now();
				frame = requestAnimationFrame(animate);
			}
		} else {
			cancelAnimationFrame(frame);
			frame = null;
			if(!canPlay) velocity = idleVelocity;
		}
	}

	function resize() {
		const width = container.clientWidth;
		const height = container.clientHeight;
		if(!width || !height) return;
		renderer.setSize(width, height, false);
		camera.aspect = width / height;
		camera.updateProjectionMatrix();
		render();
	}

	const resizeObserver = new ResizeObserver(resize);
	resizeObserver.observe(container);
	const visibilityObserver = new IntersectionObserver(([entry]) => {
		visible = entry.isIntersecting;
		syncAnimation();
	});
	visibilityObserver.observe(container);
	document.addEventListener("visibilitychange", syncAnimation);
	resize();

	return {
		setPlaying(value) {
			playing = value;
			syncAnimation();
		},
		hold(time) {
			held = true;
			introElapsed = introDuration;
			dragVelocity = 0;
			lastDragTime = time;
			syncAnimation();
		},
		dragBy(pixels, time) {
			if(!pixels) return;
			const turn = pixels / dragPixelsPerRadian;
			const elapsed = Math.max(8, time - lastDragTime);
			const sample = Math.max(-maxDragVelocity, Math.min(maxDragVelocity, turn / elapsed));
			const weight = 1 - Math.exp(-elapsed / 30);
			dragVelocity += (sample - dragVelocity) * weight;
			lastDragTime = time;
			coin.rotation.y = (coin.rotation.y + turn) % fullTurn;
			render();
		},
		release(time, coast) {
			const timeSinceDrag = Math.max(0, time - lastDragTime);
			velocity = coast ? dragVelocity * Math.exp(-timeSinceDrag / 65) : 0;
			held = false;
			syncAnimation();
		},
		dispose() {
			disposed = true;
			syncAnimation();
			resizeObserver.disconnect();
			visibilityObserver.disconnect();
			document.removeEventListener("visibilitychange", syncAnimation);
			faceGeometry.dispose();
			rim.geometry.dispose();
			for(const mesh of coin.children) mesh.material.dispose();
			textures.forEach((texture) => texture.dispose());
			reflection.dispose();
			renderer.dispose();
			renderer.forceContextLoss();
			renderer.domElement.remove();
		},
	};
}