import { chmod, copyFile, mkdir } from "node:fs/promises";
import { resolve } from "node:path";
import { fileURLToPath } from "node:url";

const root = fileURLToPath(new URL("..", import.meta.url));
const dist = resolve(root, "dist");
await mkdir(dist, { recursive: true });
await copyFile(resolve(root, "../install.sh"), resolve(dist, "install.sh"));
await chmod(resolve(dist, "install.sh"), 0o755);
