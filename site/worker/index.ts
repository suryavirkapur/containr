/// <reference types="@cloudflare/workers-types" />

import { latestRelease, normalizeChannel, normalizeReleases, type ReleaseFeed } from "./releases";

type Env = {
	ASSETS: Fetcher;
	/// normalized feed, refreshed by the cron trigger
	RELEASES: KVNamespace;
	/// optional token so github api calls aren't rate-limited by the
	/// shared cloudflare egress ip limit (60 requests an hour)
	GITHUB_TOKEN?: string;
};

const githubReleasesUrl =
	"https://api.github.com/repos/suryavirkapur/containr/releases?per_page=30";
const feedKey = "feed";
/// how long clients and the edge may reuse a response
const maxAgeSeconds = 60;
/// a feed older than this is refreshed inline instead of waiting for cron
const staleAfterMs = 30 * 60 * 1000;

class UpstreamError extends Error {}

const jsonResponse = (body: string, status: number, maxAge: number) =>
	new Response(body, {
		status,
		headers: {
			"content-type": "application/json; charset=utf-8",
			"cache-control": `public, max-age=${maxAge}`,
		},
	});

const errorBody = (message: string) => JSON.stringify({ error: message });

const fetchFeed = async (env: Env): Promise<ReleaseFeed> => {
	const headers: Record<string, string> = {
		accept: "application/vnd.github+json",
		"user-agent": "containr-release-feed/1",
		"x-github-api-version": "2022-11-28",
	};
	if (env.GITHUB_TOKEN) headers.authorization = `Bearer ${env.GITHUB_TOKEN}`;

	let response: Response;
	try {
		response = await fetch(githubReleasesUrl, {
			headers,
			signal: AbortSignal.timeout(10_000),
		});
	} catch (error) {
		const reason = error instanceof Error ? error.message : String(error);
		throw new UpstreamError(`github release lookup failed: ${reason}`);
	}
	if (!response.ok) {
		throw new UpstreamError(`github release lookup returned ${response.status}`);
	}
	return normalizeReleases(await response.json());
};

const refreshFeed = async (env: Env) => {
	const feed = await fetchFeed(env);
	await env.RELEASES.put(feedKey, JSON.stringify(feed));
	return feed;
};

const storedFeed = async (env: Env) => {
	const stored = await env.RELEASES.get<ReleaseFeed>(feedKey, "json");
	return stored ?? undefined;
};

/// the stored feed, refreshed inline only when kv is empty or far older
/// than the cron interval. a failed refresh falls back to the stored copy
const loadFeed = async (env: Env) => {
	const stored = await storedFeed(env);
	const age = stored ? Date.now() - Date.parse(stored.generated_at) : Number.POSITIVE_INFINITY;
	if (stored && age < staleAfterMs) return { feed: stored, status: "hit" };

	try {
		return { feed: await refreshFeed(env), status: "miss" };
	} catch (error) {
		if (stored) return { feed: stored, status: "stale" };
		throw error;
	}
};

const serveReleaseApi = async (env: Env, url: URL) => {
	let channel: "stable" | "prerelease" | undefined;
	if (url.pathname === "/api/releases/latest") {
		channel = normalizeChannel(url.searchParams.get("channel"));
		if (!channel) {
			return jsonResponse(errorBody("channel must be stable or prerelease"), 400, 0);
		}
	}

	let loaded: Awaited<ReturnType<typeof loadFeed>>;
	try {
		loaded = await loadFeed(env);
	} catch (error) {
		const message = error instanceof UpstreamError ? error.message : "release lookup failed";
		return jsonResponse(errorBody(message), 502, 0);
	}

	let response: Response;
	if (!channel) {
		response = jsonResponse(JSON.stringify(loaded.feed), 200, maxAgeSeconds);
	} else {
		const release = latestRelease(loaded.feed.releases, channel);
		response = release
			? jsonResponse(
					JSON.stringify({
						schema_version: 1,
						generated_at: loaded.feed.generated_at,
						channel,
						release,
					}),
					200,
					maxAgeSeconds,
				)
			: jsonResponse(errorBody(`no ${channel} release is available`), 404, maxAgeSeconds);
	}
	response.headers.set("x-containr-cache", loaded.status);
	return response;
};

const serveInstallScript = async (request: Request, env: Env) => {
	const asset = await env.ASSETS.fetch(request);
	const response = new Response(asset.body, asset);
	response.headers.set("content-type", "text/x-shellscript; charset=utf-8");
	response.headers.set("cache-control", "public, max-age=300");
	return response;
};

export default {
	async fetch(request, env): Promise<Response> {
		const url = new URL(request.url);
		if (request.method !== "GET" && request.method !== "HEAD") {
			return new Response(errorBody("method not allowed"), {
				status: 405,
				headers: {
					allow: "GET, HEAD",
					"content-type": "application/json; charset=utf-8",
				},
			});
		}

		if (url.pathname === "/install.sh") return serveInstallScript(request, env);
		if (url.pathname === "/api/releases" || url.pathname === "/api/releases/latest") {
			return serveReleaseApi(env, url);
		}
		return env.ASSETS.fetch(request);
	},

	async scheduled(_controller, env, ctx) {
		ctx.waitUntil(
			refreshFeed(env).then(
				() => undefined,
				(error) => console.error("release feed refresh failed", error),
			),
		);
	},
} satisfies ExportedHandler<Env>;
