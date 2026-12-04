import { resolve } from "node:path";
import { fileURLToPath } from "node:url";
import tailwindcss from "@tailwindcss/vite";
import { defineConfig } from "vite";
import solidPlugin from "vite-plugin-solid";
import { catalogPlugin } from "./scripts/catalog-plugin.mjs";

const root = fileURLToPath(new URL(".", import.meta.url));

export default defineConfig({
	plugins: [tailwindcss(), catalogPlugin(), solidPlugin()],
	server: {
		port: 4174,
		fs: {
			allow: [root, resolve(root, "..")],
		},
	},
	build: {
		target: "esnext",
		rollupOptions: {
			input: {
				main: resolve(root, "index.html"),
				docs: resolve(root, "docs/index.html"),
				changelog: resolve(root, "changelog/index.html"),
			},
		},
	},
});
