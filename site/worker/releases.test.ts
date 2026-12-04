import { describe, expect, it } from "vitest";
import { latestRelease, normalizeChannel, normalizeReleases, parseVersion } from "./releases";

const githubRelease = (overrides: Record<string, unknown>) => ({
	tag_name: "v0.1.17-alpha",
	name: "v0.1.17-alpha",
	html_url: "https://github.com/suryavirkapur/containr/releases/tag/v0.1.17-alpha",
	body: "notes",
	published_at: "2026-10-08T12:00:00Z",
	draft: false,
	prerelease: true,
	assets: [],
	...overrides,
});

const asset = (name: string) => ({
	name,
	browser_download_url: `https://github.com/suryavirkapur/containr/releases/download/v0.1.17-alpha/${name}`,
});

describe("normalizeReleases", () => {
	it("normalizes releases and per-platform asset companions", () => {
		const feed = normalizeReleases(
			[
				githubRelease({
					assets: [
						asset("containr-linux-amd64"),
						asset("containr-linux-amd64.sha256"),
						asset("containr-linux-amd64.sig"),
						asset("containr-linux-arm64"),
						asset("containr-linux-arm64.sha256"),
						asset("unrelated"),
					],
				}),
			],
			new Date("2026-12-04T00:00:00Z"),
		);

		expect(feed.schema_version).toBe(1);
		expect(feed.generated_at).toBe("2026-12-04T00:00:00.000Z");
		expect(feed.releases).toHaveLength(1);
		const [release] = feed.releases;
		expect(release.version).toBe("0.1.17-alpha");
		expect(release.tag).toBe("v0.1.17-alpha");
		expect(release.prerelease).toBe(true);
		expect(release.notes).toBe("notes");
		expect(release.assets["linux-amd64"]).toEqual({
			url: "https://github.com/suryavirkapur/containr/releases/download/v0.1.17-alpha/containr-linux-amd64",
			sha256_url:
				"https://github.com/suryavirkapur/containr/releases/download/v0.1.17-alpha/containr-linux-amd64.sha256",
			signature_url:
				"https://github.com/suryavirkapur/containr/releases/download/v0.1.17-alpha/containr-linux-amd64.sig",
		});
		expect(release.assets["linux-arm64"]?.signature_url).toBeUndefined();
	});

	it("skips drafts and malformed versions", () => {
		const feed = normalizeReleases([
			githubRelease({ tag_name: "nightly" }),
			githubRelease({ tag_name: "v0.2.0", draft: true }),
			githubRelease({ tag_name: "v0.1.0", prerelease: false }),
		]);

		expect(feed.releases.map((release) => release.version)).toEqual(["0.1.0"]);
	});

	it("treats semver prerelease tags as prereleases even when github does not", () => {
		const feed = normalizeReleases([
			githubRelease({ tag_name: "0.1.18-alpha.1", prerelease: false }),
		]);

		expect(feed.releases[0]?.prerelease).toBe(true);
	});

	it("sorts by semver rather than lexicographic tag order", () => {
		const feed = normalizeReleases([
			githubRelease({ tag_name: "v0.1.9" }),
			githubRelease({ tag_name: "v0.1.10" }),
			githubRelease({ tag_name: "v0.1.10-alpha.1" }),
			githubRelease({ tag_name: "v0.1.10-alpha" }),
		]);

		expect(feed.releases.map((release) => release.version)).toEqual([
			"0.1.10",
			"0.1.10-alpha.1",
			"0.1.10-alpha",
			"0.1.9",
		]);
	});
});

describe("latestRelease", () => {
	const feed = normalizeReleases([
		githubRelease({ tag_name: "v0.1.18-alpha", prerelease: true }),
		githubRelease({ tag_name: "v0.1.17", prerelease: false }),
	]);

	it("returns the newest stable for the stable channel", () => {
		expect(latestRelease(feed.releases, "stable")?.version).toBe("0.1.17");
	});

	it("lets the prerelease channel see every release", () => {
		expect(latestRelease(feed.releases, "prerelease")?.version).toBe("0.1.18-alpha");
	});
});

describe("input validation", () => {
	it("parses plain and v-prefixed versions", () => {
		expect(parseVersion("v1.2.3")?.version).toBe("1.2.3");
		expect(parseVersion("1.2.3-rc.1+build.5")?.version).toBe("1.2.3-rc.1");
		expect(parseVersion("1.2")).toBeUndefined();
	});

	it("validates channels", () => {
		expect(normalizeChannel(null)).toBe("stable");
		expect(normalizeChannel("stable")).toBe("stable");
		expect(normalizeChannel("prerelease")).toBe("prerelease");
		expect(normalizeChannel("beta")).toBeUndefined();
	});
});
