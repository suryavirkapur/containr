import BookOpen from "lucide-solid/icons/book-open";
import Search from "lucide-solid/icons/search";
import { createEffect, createMemo, createSignal, For, onCleanup, onMount, Show } from "solid-js";
import Layout from "../components/Layout";
import Markdown from "../components/Markdown";
import { siteDocuments } from "../lib/content";

const hashSlug = () => decodeURIComponent(window.location.hash.replace(/^#/, ""));

const Docs = () => {
	const initial = hashSlug();
	const [activeSlug, setActiveSlug] = createSignal(
		siteDocuments.some((doc) => doc.slug === initial) ? initial : siteDocuments[0]?.slug,
	);
	const [query, setQuery] = createSignal("");
	let articleRef: HTMLElement | undefined;

	onMount(() => {
		const onHashChange = () => {
			const slug = hashSlug();
			if (siteDocuments.some((doc) => doc.slug === slug)) setActiveSlug(slug);
		};
		window.addEventListener("hashchange", onHashChange);
		onCleanup(() => window.removeEventListener("hashchange", onHashChange));
	});

	const activeDocument = createMemo(
		() => siteDocuments.find((doc) => doc.slug === activeSlug()) ?? siteDocuments[0],
	);

	const filteredDocuments = createMemo(() => {
		const needle = query().trim().toLowerCase();
		if (!needle) return siteDocuments;
		return siteDocuments.filter((doc) =>
			`${doc.title} ${doc.summary} ${doc.slug}`.toLowerCase().includes(needle),
		);
	});

	createEffect(() => {
		const doc = activeDocument();
		if (doc) document.title = `${doc.title} — containr docs`;
	});

	return (
		<Layout page="docs">
			<section class="border-b bg-bg-subtle py-14 sm:py-16">
				<div class="mx-auto max-w-7xl px-4 sm:px-6 lg:px-8">
					<p class="eyebrow">
						<BookOpen aria-hidden="true" />
						Imported from the repository at build time
					</p>
					<h1 class="mt-5 max-w-3xl text-4xl font-[650] tracking-[-0.045em] sm:text-5xl">
						containr docs
					</h1>
					<p class="mt-4 max-w-2xl text-base leading-7 text-fg-muted">
						The Markdown files in the repository's docs directory are rendered here directly, so
						this page changes when the source documentation changes.
					</p>
				</div>
			</section>
			<div class="mx-auto grid max-w-7xl gap-8 px-4 py-10 sm:px-6 lg:grid-cols-[280px_minmax(0,1fr)] lg:px-8 lg:py-14">
				<aside class="lg:sticky lg:top-24 lg:h-fit" aria-label="Documentation navigation">
					<div class="card p-3">
						<label for="docs-search" class="sr-only">
							Search documentation
						</label>
						<div class="relative">
							<Search
								width={15}
								height={15}
								class="pointer-events-none absolute top-1/2 left-3 -translate-y-1/2 text-fg-faint"
							/>
							<input
								id="docs-search"
								type="search"
								value={query()}
								onInput={(event) => setQuery(event.currentTarget.value)}
								placeholder="Search docs"
								class="h-10 w-full rounded-lg border bg-surface pr-3 pl-9 text-sm text-fg placeholder:text-fg-faint"
							/>
						</div>
						<nav class="mt-3 grid gap-1" aria-label="Documents">
							<For each={filteredDocuments()}>
								{(doc) => (
									<a
										href={`#${doc.slug}`}
										class="doc-sidebar-link"
										aria-current={doc.slug === activeDocument()?.slug ? "page" : undefined}
										onClick={() => {
											setActiveSlug(doc.slug);
											articleRef?.focus({ preventScroll: true });
										}}
									>
										<span>{doc.title}</span>
									</a>
								)}
							</For>
							<Show when={filteredDocuments().length === 0}>
								<p class="px-2 py-4 text-sm text-fg-subtle">No documents match this search.</p>
							</Show>
						</nav>
					</div>
				</aside>
				<Show when={activeDocument()} keyed>
					{(doc) => (
						<article
							ref={articleRef}
							tabIndex={-1}
							class="card min-w-0 scroll-mt-24 p-5 outline-none sm:p-8 lg:p-10"
							aria-labelledby="document-title"
						>
							<div class="mb-7 flex flex-wrap items-center gap-2 border-b pb-5">
								<span class="badge badge-accent">docs/{doc.slug}.md</span>
								<span class="text-xs text-fg-subtle">
									Rendered without copying the Markdown into the website source
								</span>
							</div>
							<div id="document-title" class="sr-only">
								{doc.title}
							</div>
							<Markdown html={doc.html} />
						</article>
					)}
				</Show>
			</div>
		</Layout>
	);
};

export default Docs;
