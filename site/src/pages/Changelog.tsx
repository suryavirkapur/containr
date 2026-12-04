import ScrollText from "lucide-solid/icons/scroll-text";
import Search from "lucide-solid/icons/search";
import { createMemo, createSignal, For, Show } from "solid-js";
import Layout from "../components/Layout";
import Markdown from "../components/Markdown";
import { changelogReleases } from "../lib/content";

const Changelog = () => {
	const [query, setQuery] = createSignal("");
	const filteredReleases = createMemo(() => {
		const needle = query().trim().toLowerCase();
		if (!needle) return changelogReleases;
		return changelogReleases.filter((release) =>
			`${release.heading} ${release.text}`.toLowerCase().includes(needle),
		);
	});

	return (
		<Layout page="changelog">
			<section class="border-b bg-bg-subtle py-14 sm:py-16">
				<div class="mx-auto max-w-7xl px-4 sm:px-6 lg:px-8">
					<p class="eyebrow">
						<ScrollText aria-hidden="true" />
						Rendered from CHANGELOG.md
					</p>
					<h1 class="mt-5 max-w-3xl text-4xl font-[650] tracking-[-0.045em] sm:text-5xl">
						Changelog
					</h1>
					<p class="mt-4 max-w-2xl text-base leading-7 text-fg-muted">
						Release notes are imported from the repository at build time and grouped into readable
						entries here.
					</p>
				</div>
			</section>
			<div class="mx-auto grid max-w-7xl gap-8 px-4 py-10 sm:px-6 lg:grid-cols-[270px_minmax(0,1fr)] lg:px-8 lg:py-14">
				<aside class="lg:sticky lg:top-24 lg:h-fit" aria-label="Changelog navigation">
					<div class="card p-3">
						<label for="changelog-search" class="sr-only">
							Search changelog
						</label>
						<div class="relative">
							<Search
								width={15}
								height={15}
								class="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-fg-faint"
							/>
							<input
								id="changelog-search"
								type="search"
								value={query()}
								onInput={(event) => setQuery(event.currentTarget.value)}
								placeholder="Search releases"
								class="h-10 w-full rounded-lg border bg-surface pr-3 pl-9 text-sm text-fg placeholder:text-fg-faint"
							/>
						</div>
						<nav
							class="mt-4 grid max-h-[420px] gap-1 overflow-y-auto pr-1"
							aria-label="Release index"
						>
							<For each={filteredReleases()}>
								{(release) => (
									<a href={`#${release.id}`} class="doc-sidebar-link">
										<span class="truncate">{release.version}</span>
										<Show when={release.date}>
											<span class="shrink-0 text-[11px] text-fg-faint">{release.date}</span>
										</Show>
									</a>
								)}
							</For>
						</nav>
					</div>
				</aside>
				<div class="grid min-w-0 gap-5">
					<For each={filteredReleases()}>
						{(release, index) => (
							<article id={release.id} class="card scroll-mt-24 p-5 sm:p-7">
								<header class="flex flex-wrap items-center gap-3 border-b pb-4">
									<h2 class="text-xl font-semibold tracking-[-0.02em]">{release.version}</h2>
									<Show when={release.date}>
										<span class="badge">{release.date}</span>
									</Show>
									<Show when={index() === 0}>
										<span class="badge badge-accent">latest entry</span>
									</Show>
								</header>
								<Markdown html={release.html} class="markdown-body mt-2" />
							</article>
						)}
					</For>
					<Show when={filteredReleases().length === 0}>
						<div class="card p-8 text-center text-sm text-fg-subtle">
							No releases match this search.
						</div>
					</Show>
				</div>
			</div>
		</Layout>
	);
};

export default Changelog;
