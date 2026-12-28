import js from "@eslint/js";

export default [
  {
    ...js.configs.recommended,
    files: ["scripts/**/*.mjs"],
    languageOptions: {
      globals: Object.fromEntries(
        ["Buffer", "console", "process", "URL", "fetch", "setTimeout", "clearTimeout", "AbortSignal", "structuredClone"]
          .map((name) => [name, "readonly"]),
      ),
    },
  },
];
