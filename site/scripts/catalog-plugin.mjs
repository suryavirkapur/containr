import { readdirSync, readFileSync } from "node:fs";
import { join } from "node:path";
import { fileURLToPath } from "node:url";

const virtualId = "virtual:containr-catalog";
const resolvedVirtualId = `\0${virtualId}`;
const catalogDir = fileURLToPath(new URL("../../web/src/lib/catalog/apps", import.meta.url));

// keep the showcase in the catalog's own category order, then include any
// newly added category files alphabetically.
const preferredFileOrder = [
	"cms.ts",
	"analytics.ts",
	"automation.ts",
	"monitoring.ts",
	"developer.ts",
	"databases.ts",
	"files.ts",
	"business.ts",
	"media.ts",
	"ai.ts",
	"kanidm.ts",
	"ory.ts",
	"other.ts",
];

const templatePattern =
	/\{\s*id:\s*"([^"]+)",\s*name:\s*"([^"]+)",\s*description:\s*(?:\r?\n\s*)?"((?:[^"\\]|\\.)*)",\s*category:\s*"([^"]+)",\s*color:\s*([^,\r\n]+),\s*website:\s*"([^"]+)"/g;

const decodeString = (value) => JSON.parse(`"${value}"`);

const extractCatalog = () => {
	const files = readdirSync(catalogDir)
		.filter((file) => file.endsWith(".ts"))
		.sort((a, b) => {
			const aIndex = preferredFileOrder.indexOf(a);
			const bIndex = preferredFileOrder.indexOf(b);
			if (aIndex !== -1 || bIndex !== -1) {
				return (
					(aIndex === -1 ? preferredFileOrder.length : aIndex) -
					(bIndex === -1 ? preferredFileOrder.length : bIndex)
				);
			}
			return a.localeCompare(b);
		});

	const apps = [];
	for (const file of files) {
		const source = readFileSync(join(catalogDir, file), "utf8");
		const constants = new Map(
			[...source.matchAll(/const\s+([A-Z0-9_]+)\s*=\s*"(#[0-9a-fA-F]{3,8})"/g)].map((match) => [
				match[1],
				match[2],
			]),
		);

		for (const match of source.matchAll(templatePattern)) {
			const colorExpression = match[5].trim();
			const color = colorExpression.startsWith('"')
				? JSON.parse(colorExpression)
				: (constants.get(colorExpression) ?? "#4f46e5");
			apps.push({
				id: match[1],
				name: decodeString(match[2]),
				description: decodeString(match[3]),
				category: match[4],
				color,
				website: match[6],
			});
		}
	}

	if (apps.length === 0) {
		throw new Error(`no catalog entries could be extracted from ${catalogDir}`);
	}
	return apps;
};

export const catalogPlugin = () => ({
	name: "containr-catalog-source",
	resolveId(id) {
		if (id === virtualId) return resolvedVirtualId;
	},
	load(id) {
		if (id !== resolvedVirtualId) return null;
		return `export default ${JSON.stringify(extractCatalog(), null, 2)};`;
	},
});
