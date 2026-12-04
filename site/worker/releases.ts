export type ReleaseChannel = "stable" | "prerelease";
export type Platform = "linux-amd64" | "linux-arm64";

export type PlatformAsset = {
	url: string;
	sha256_url?: string;
	signature_url?: string;
};

export type FeedRelease = {
	version: string;
	tag: string;
	prerelease: boolean;
	name: string | null;
	notes: string | null;
	published_at: string | null;
	html_url: string;
	assets: Partial<Record<Platform, PlatformAsset>>;
};

export type ReleaseFeed = {
	schema_version: 1;
	generated_at: string;
	releases: FeedRelease[];
};

type GithubAsset = {
	name?: unknown;
	browser_download_url?: unknown;
};

type GithubRelease = {
	tag_name?: unknown;
	name?: unknown;
	html_url?: unknown;
	body?: unknown;
	published_at?: unknown;
	draft?: unknown;
	prerelease?: unknown;
	assets?: unknown;
};

type VersionParts = {
	major: number;
	minor: number;
	patch: number;
	prerelease: string[];
};

const versionPattern =
	/^v?(\d+)\.(\d+)\.(\d+)(?:-([0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*))?(?:\+[0-9A-Za-z-]+(?:\.[0-9A-Za-z-]+)*)?$/;

export const platforms: Platform[] = ["linux-amd64", "linux-arm64"];

export const normalizeChannel = (value: string | null): ReleaseChannel | undefined => {
	if (value === null || value === "" || value === "stable") return "stable";
	if (value === "prerelease") return "prerelease";
	return undefined;
};

export const parseVersion = (tag: string): { version: string; parts: VersionParts } | undefined => {
	const match = tag.trim().match(versionPattern);
	if (!match) return undefined;
	const [, major, minor, patch, prerelease = ""] = match;
	const version = `${major}.${minor}.${patch}${prerelease ? `-${prerelease}` : ""}`;
	return {
		version,
		parts: {
			major: Number(major),
			minor: Number(minor),
			patch: Number(patch),
			prerelease: prerelease ? prerelease.split(".") : [],
		},
	};
};

const compareIdentifier = (left: string, right: string) => {
	const leftNumeric = /^\d+$/.test(left);
	const rightNumeric = /^\d+$/.test(right);
	if (leftNumeric && rightNumeric) return Number(left) - Number(right);
	if (leftNumeric) return -1;
	if (rightNumeric) return 1;
	return left < right ? -1 : left > right ? 1 : 0;
};

/** semver ordering, ascending; build metadata is ignored */
export const compareVersions = (left: VersionParts, right: VersionParts): number => {
	for (const key of ["major", "minor", "patch"] as const) {
		const difference = left[key] - right[key];
		if (difference !== 0) return difference;
	}
	if (left.prerelease.length === 0 && right.prerelease.length === 0) return 0;
	if (left.prerelease.length === 0) return 1;
	if (right.prerelease.length === 0) return -1;
	const length = Math.max(left.prerelease.length, right.prerelease.length);
	for (let index = 0; index < length; index += 1) {
		const leftIdentifier = left.prerelease[index];
		const rightIdentifier = right.prerelease[index];
		if (leftIdentifier === undefined) return -1;
		if (rightIdentifier === undefined) return 1;
		const comparison = compareIdentifier(leftIdentifier, rightIdentifier);
		if (comparison !== 0) return comparison;
	}
	return 0;
};

const stringOrNull = (value: unknown) => (typeof value === "string" ? value : null);

const normalizeAssets = (value: unknown): FeedRelease["assets"] => {
	if (!Array.isArray(value)) return {};
	const urls = new Map<string, string>();
	for (const asset of value as GithubAsset[]) {
		if (typeof asset?.name !== "string" || typeof asset?.browser_download_url !== "string") {
			continue;
		}
		urls.set(asset.name, asset.browser_download_url);
	}

	const normalized: FeedRelease["assets"] = {};
	for (const platform of platforms) {
		const artifact = `containr-${platform}`;
		const url = urls.get(artifact);
		if (!url) continue;
		const sha256Url = urls.get(`${artifact}.sha256`);
		const signatureUrl = urls.get(`${artifact}.sig`);
		normalized[platform] = {
			url,
			...(sha256Url ? { sha256_url: sha256Url } : {}),
			...(signatureUrl ? { signature_url: signatureUrl } : {}),
		};
	}
	return normalized;
};

/** converts the GitHub releases API shape into containr's stable feed shape */
export const normalizeReleases = (input: unknown, now = new Date()): ReleaseFeed => {
	const releases = (Array.isArray(input) ? input : [])
		.map((value) => {
			const release = value as GithubRelease;
			if (release?.draft === true || typeof release.tag_name !== "string") return undefined;
			const parsed = parseVersion(release.tag_name);
			const htmlUrl = stringOrNull(release.html_url);
			if (!parsed || !htmlUrl) return undefined;

			return {
				release: {
					version: parsed.version,
					tag: release.tag_name,
					prerelease: release.prerelease === true || parsed.parts.prerelease.length > 0,
					name: stringOrNull(release.name),
					notes: stringOrNull(release.body),
					published_at: stringOrNull(release.published_at),
					html_url: htmlUrl,
					assets: normalizeAssets(release.assets),
				} satisfies FeedRelease,
				parts: parsed.parts,
			};
		})
		.filter((entry): entry is { release: FeedRelease; parts: VersionParts } => Boolean(entry))
		.sort((left, right) => compareVersions(right.parts, left.parts))
		.map((entry) => entry.release);

	return {
		schema_version: 1,
		generated_at: now.toISOString(),
		releases,
	};
};

/** releases are sorted newest first; prerelease means every published channel */
export const latestRelease = (
	releases: FeedRelease[],
	channel: ReleaseChannel,
): FeedRelease | undefined =>
	releases.find((release) => channel === "prerelease" || !release.prerelease);
