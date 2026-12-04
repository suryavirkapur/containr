import { marked } from "marked";
import changelogSource from "../../../CHANGELOG.md?raw";

const documentModules = import.meta.glob("../../../docs/*.md", {
	eager: true,
	query: "?raw",
	import: "default",
}) as Record<string, string>;

export type SiteDocument = {
	slug: string;
	title: string;
	summary: string;
	source: string;
	html: string;
};

export type ChangelogRelease = {
	id: string;
	heading: string;
	version: string;
	date?: string;
	text: string;
	html: string;
};

const markdownLinkTargets = (source: string) =>
	source.replace(/\]\((?:\.\/)?(?:docs\/)?([a-z0-9-]+)\.md\)/gi, "](#$1)");

const addExternalLinkAttributes = (html: string) =>
	html.replace(
		/<a href="(https?:\/\/[^"]+)"/g,
		(_match, href) => `<a href="${href}" target="_blank" rel="noreferrer noopener"`,
	);

export const renderMarkdown = (source: string) =>
	addExternalLinkAttributes(marked.parse(markdownLinkTargets(source)) as string);

const plainText = (line: string) =>
	line
		.replace(/\[([^\]]+)\]\([^)]+\)/g, "$1")
		.replace(/[`*_]/g, "")
		.trim();

const documentOrder = ["mcp", "one-click-apps", "cloudflare", "everything-is-a-service"];

const parseDocument = (path: string, source: string): SiteDocument => {
	const fileName = path.split("/").pop() ?? path;
	const slug = fileName.replace(/\.md$/, "");
	const lines = source.split("\n");
	const title = plainText(lines.find((line) => line.startsWith("# "))?.slice(2) ?? slug);
	const summary = plainText(
		lines.find((line) => line.trim() && !line.startsWith("#") && !line.startsWith("Status:")) ??
			"Repository documentation",
	);
	return {
		slug,
		title,
		summary,
		source,
		html: renderMarkdown(source),
	};
};

export const siteDocuments = Object.entries(documentModules)
	.map(([path, source]) => parseDocument(path, source))
	.sort((a, b) => {
		const aIndex = documentOrder.indexOf(a.slug);
		const bIndex = documentOrder.indexOf(b.slug);
		return (
			(aIndex === -1 ? documentOrder.length : aIndex) -
				(bIndex === -1 ? documentOrder.length : bIndex) || a.title.localeCompare(b.title)
		);
	});

const releaseHeadingPattern =
	/^(unreleased|(\d+\.\d+\.\d+(?:-[a-z0-9.]+)?)(?:\s*(?:\(|-\s*)(\d{4}-\d{2}-\d{2})\)?)?)$/i;

const slugify = (value: string) =>
	value
		.toLowerCase()
		.replace(/[^a-z0-9]+/g, "-")
		.replace(/^-|-$/g, "");

export const parseChangelog = (source: string): ChangelogRelease[] => {
	const releases: { heading: string; body: string[] }[] = [];
	let current: { heading: string; body: string[] } | undefined;

	for (const line of source.split("\n")) {
		const trimmed = line.trim();
		if (releaseHeadingPattern.test(trimmed)) {
			current = { heading: trimmed, body: [] };
			releases.push(current);
		} else if (current) {
			current.body.push(line);
		}
	}

	return releases.map((release, index) => {
		const match = release.heading.match(releaseHeadingPattern);
		const version = match?.[2] ?? "unreleased";
		const date = match?.[3];
		return {
			id: `${slugify(release.heading)}-${index}`,
			heading: release.heading,
			version,
			date,
			text: release.body.join("\n").trim(),
			html: renderMarkdown(release.body.join("\n").trim()),
		};
	});
};

export const changelogReleases = parseChangelog(changelogSource);
