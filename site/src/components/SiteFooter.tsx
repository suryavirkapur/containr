import ExternalLink from "lucide-solid/icons/external-link";
import SiteLogo from "./SiteLogo";

const githubUrl = "https://github.com/suryavirkapur/containr";

const SiteFooter = () => (
	<footer class="border-t bg-bg-subtle">
		<div class="mx-auto grid max-w-7xl gap-10 px-4 py-12 sm:px-6 md:grid-cols-[1.4fr_1fr_1fr] lg:px-8">
			<div>
				<div class="flex items-center gap-2.5 font-semibold tracking-[-0.02em]">
					<SiteLogo />
					containr
				</div>
				<p class="mt-4 max-w-md text-sm leading-6 text-fg-muted">
					A self-hosted PaaS in a single static Rust binary. Deploy services, databases and
					one-click apps on your own Linux server.
				</p>
				<a
					href={githubUrl}
					target="_blank"
					rel="noreferrer noopener"
					class="btn btn-secondary btn-sm mt-5"
				>
					View on GitHub
					<ExternalLink aria-hidden="true" />
				</a>
			</div>
			<nav aria-label="Product links">
				<h2 class="text-sm font-semibold">Product</h2>
				<ul class="mt-4 grid gap-2.5 text-sm text-fg-muted">
					<li>
						<a class="hover:text-fg" href="/#features">
							Features
						</a>
					</li>
					<li>
						<a class="hover:text-fg" href="/#deploy">
							Deploy methods
						</a>
					</li>
					<li>
						<a class="hover:text-fg" href="/#apps">
							One-click apps
						</a>
					</li>
					<li>
						<a class="hover:text-fg" href="/#compare">
							Compare
						</a>
					</li>
				</ul>
			</nav>
			<nav aria-label="Project links">
				<h2 class="text-sm font-semibold">Project</h2>
				<ul class="mt-4 grid gap-2.5 text-sm text-fg-muted">
					<li>
						<a class="hover:text-fg" href="/docs/">
							Docs
						</a>
					</li>
					<li>
						<a class="hover:text-fg" href="/docs/#mcp">
							MCP & API
						</a>
					</li>
					<li>
						<a class="hover:text-fg" href="/changelog/">
							Changelog
						</a>
					</li>
					<li>
						<a
							class="inline-flex items-center gap-1 hover:text-fg"
							href={githubUrl}
							target="_blank"
							rel="noreferrer noopener"
						>
							GitHub
							<ExternalLink width={13} height={13} aria-hidden="true" />
						</a>
					</li>
				</ul>
			</nav>
		</div>
		<div class="border-t">
			<div class="mx-auto flex max-w-7xl flex-col gap-2 px-4 py-5 text-xs text-fg-subtle sm:flex-row sm:items-center sm:justify-between sm:px-6 lg:px-8">
				<span>containr</span>
				<span>No trackers. Fonts are served locally.</span>
			</div>
		</div>
	</footer>
);

export default SiteFooter;
