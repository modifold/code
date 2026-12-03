import nextVitals from "eslint-config-next/core-web-vitals";

export default [
	...nextVitals,
	{
		rules: {
			"no-undef": "error",
			"react-hooks/error-boundaries": "warn",
			"react-hooks/immutability": "warn",
			"react-hooks/preserve-manual-memoization": "warn",
			"react-hooks/purity": "warn",
			"react-hooks/refs": "warn",
			"react-hooks/set-state-in-effect": "warn",
		},
	},
];