/// <reference types="@cloudflare/workers-types" />

import { latestRelease, normalizeChannel, normalizeReleases } from "./releases";

type Env = {
	ASSETS: Fetcher;
};

const githubReleasesUrl =
	"https://api.github.com/repos/suryavirkapur/containr/releases?per_page=30";
const freshTtlSeconds = 300;
const staleTtlSeconds = 24 * 60 * 60;

class UpstreamError extends Error {
	constructor(
		message: string,
		readonly status: number,
	) {
		super(message);
	}
}

const jsonResponse = (body: string, status: number, maxAge: number) =>
	new Response(body, {
		status,
		headers: {
			"content-type": "application/json; charset=utf-8",
			"cache-control": `public, max-age=${maxAge}`,
		},
	});

const errorBody = (message: string) => JSON.stringify({ error: message });

const cacheKeys = (path: string, channel?: string) => {
	const suffix = channel ? `?channel=${encodeURIComponent(channel)}` : "";
	const base = `https://containr-feed.internal${path}${suffix}`;
	return {
		fresh: new Request(base),
		stale: new Request(`${base}${suffix ? "&" : "?"}stale=1`),
	};
};

const workerCache = () => (caches as unknown as { default: Cache }).default;

const cached = async (key: Request, cacheStatus: string, warning?: string) => {
	const match = await workerCache().match(key);
	if (!match) return undefined;
	const response = new Response(match.body, match);
	response.headers.set("x-containr-cache", cacheStatus);
	if (warning) response.headers.set("warning", warning);
	return response;
};

const storeInCache = (
	ctx: ExecutionContext,
	freshKey: Request,
	staleKey: Request,
	body: string,
	status: number,
) => {
	const writes = Promise.all([
		workerCache().put(freshKey, jsonResponse(body, status, freshTtlSeconds)),
		workerCache().put(staleKey, jsonResponse(body, status, staleTtlSeconds)),
	]).catch(() => undefined);
	ctx.waitUntil(writes);
};

const fetchGithubReleases = async () => {
	let response: Response;
	try {
		response = await fetch(githubReleasesUrl, {
			headers: {
				accept: "application/vnd.github+json",
				"user-agent": "containr-release-feed/1",
			},
			signal: AbortSignal.timeout(10_000),
		});
	} catch (error) {
		throw new UpstreamError(
			`github release lookup failed: ${error instanceof Error ? error.message : String(error)}`,
			502,
		);
	}
	if (!response.ok) {
		throw new UpstreamError(`github release lookup returned ${response.status}`, 502);
	}
	return response.json();
};

const releasePayload = async (pathname: string, channel: "stable" | "prerelease" | undefined) => {
	const githubReleases = await fetchGithubReleases();
	const feed = normalizeReleases(githubReleases);
	if (pathname === "/api/releases") {
		return { status: 200, body: JSON.stringify(feed) };
	}

	const release = latestRelease(feed.releases, channel ?? "stable");
	if (!release) {
		return {
			status: 404,
			body: errorBody(`no ${channel ?? "stable"} release is available`),
		};
	}
	return {
		status: 200,
		body: JSON.stringify({
			schema_version: 1,
			generated_at: feed.generated_at,
			channel: channel ?? "stable",
			release,
		}),
	};
};

const serveReleaseApi = async (ctx: ExecutionContext, url: URL) => {
	let channel: "stable" | "prerelease" | undefined;
	if (url.pathname === "/api/releases/latest") {
		channel = normalizeChannel(url.searchParams.get("channel"));
		if (!channel) {
			return jsonResponse(errorBody("channel must be stable or prerelease"), 400, 0);
		}
	}

	const keys = cacheKeys(url.pathname, channel);
	const fresh = await cached(keys.fresh, "hit");
	if (fresh) return fresh;

	try {
		const result = await releasePayload(url.pathname, channel);
		storeInCache(ctx, keys.fresh, keys.stale, result.body, result.status);
		const response = jsonResponse(result.body, result.status, freshTtlSeconds);
		response.headers.set("x-containr-cache", "miss");
		return response;
	} catch (error) {
		const stale = await cached(keys.stale, "stale", '110 - "stale release feed"');
		if (stale) return stale;
		const message = error instanceof UpstreamError ? error.message : "release lookup failed";
		return jsonResponse(errorBody(message), 502, 0);
	}
};

const serveInstallScript = async (request: Request, env: Env) => {
	const asset = await env.ASSETS.fetch(request);
	const response = new Response(asset.body, asset);
	response.headers.set("content-type", "text/x-shellscript; charset=utf-8");
	response.headers.set("cache-control", "public, max-age=300");
	return response;
};

export default {
	async fetch(request, env, ctx): Promise<Response> {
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
			return serveReleaseApi(ctx, url);
		}
		return env.ASSETS.fetch(request);
	},
} satisfies ExportedHandler<Env>;
