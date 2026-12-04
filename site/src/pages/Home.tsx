import Activity from "lucide-solid/icons/activity";
import ArrowRight from "lucide-solid/icons/arrow-right";
import Bot from "lucide-solid/icons/bot";
import Check from "lucide-solid/icons/check";
import Cloud from "lucide-solid/icons/cloud";
import Container from "lucide-solid/icons/container";
import Database from "lucide-solid/icons/database";
import ExternalLink from "lucide-solid/icons/external-link";
import FileCode from "lucide-solid/icons/file-code";
import Folder from "lucide-solid/icons/folder";
import GitBranch from "lucide-solid/icons/git-branch";
import Globe from "lucide-solid/icons/globe";
import Key from "lucide-solid/icons/key";
import Layers from "lucide-solid/icons/layers";
import Lock from "lucide-solid/icons/lock";
import Network from "lucide-solid/icons/network";
import Package from "lucide-solid/icons/package";
import RefreshCw from "lucide-solid/icons/refresh-cw";
import Rocket from "lucide-solid/icons/rocket";
import Server from "lucide-solid/icons/server";
import Shield from "lucide-solid/icons/shield";
import Terminal from "lucide-solid/icons/terminal";
import Upload from "lucide-solid/icons/upload";
import Webhook from "lucide-solid/icons/webhook";
import Workflow from "lucide-solid/icons/workflow";
import { For, type JSX } from "solid-js";
import CopyButton from "../components/CopyButton";
import Layout from "../components/Layout";
import { appInitials, catalogApps, catalogCategories, representativeApps } from "../lib/catalog";

const githubUrl = "https://github.com/suryavirkapur/containr";
const installCommand =
	"curl -fsSL https://containr.svk77.com/install.sh | sudo sh -s -- --domain example.com --email you@example.com";
const rawInstallUrl = "https://raw.githubusercontent.com/suryavirkapur/containr/main/install.sh";

const features: Array<{ icon: JSX.Element; title: string; copy: string }> = [
	{
		icon: <Layers />,
		title: "One service model",
		copy: "Web apps, workers, cron jobs, databases and queues live in one inventory with the same deployments, settings and lifecycle actions.",
	},
	{
		icon: <Network />,
		title: "Network-boundary groups",
		copy: "Services in the same group share an internal Docker network. Services outside it stay isolated, without forcing a project lifecycle on them.",
	},
	{
		icon: <Globe />,
		title: "Domains, HTTPS and access",
		copy: "Generated service URLs, custom domains, automatic certificates, per-domain HTTPS, basic auth, containr login and direct port mappings.",
	},
	{
		icon: <Folder />,
		title: "Persistent data and config",
		copy: "Named and shared volumes, host paths for admins, a browser file manager, uploads, downloads and read-only config files mounted into containers.",
	},
	{
		icon: <Activity />,
		title: "Live operations",
		copy: "Follow logs, inspect per-service metrics, open a container shell, monitor host resources and roll back to a previous deployment snapshot.",
	},
	{
		icon: <Server />,
		title: "Server maintenance",
		copy: "Docker disk usage and cleanup, registry credentials, database backup downloads, checksum-verified updates and an optional Cloudflare Tunnel.",
	},
];

const deployMethods: Array<{ icon: JSX.Element; title: string; copy: string }> = [
	{
		icon: <GitBranch />,
		title: "Git repositories",
		copy: "Deploy branches from GitHub or another git remote, with build logs and automatic deploys after pushes.",
	},
	{
		icon: <Container />,
		title: "Container images",
		copy: "Run public or private registry images directly, then redeploy a new tag when one is ready.",
	},
	{
		icon: <Upload />,
		title: "Directory uploads",
		copy: "Pack a local directory or send an existing tar archive when the source does not live in git.",
	},
	{
		icon: <FileCode />,
		title: "Dockerfiles",
		copy: "Paste or upload a Dockerfile for a focused build without first publishing an image.",
	},
	{
		icon: <Webhook />,
		title: "Push webhooks",
		copy: "Connect repository pushes to redeploys and inspect every deployment from the service history.",
	},
	{
		icon: <Terminal />,
		title: "The containr CLI",
		copy: "Trigger git, upload and Dockerfile deploys from scripts or your shell with containr-cmd.",
	},
];

const securityPoints: Array<{ icon: JSX.Element; title: string; copy: string }> = [
	{
		icon: <Shield />,
		title: "Hybrid key exchange",
		copy: "containr prefers X25519MLKEM768, pairing the established X25519 curve with ML-KEM-768 while keeping classical groups as fallbacks.",
	},
	{
		icon: <Lock />,
		title: "Modern primitives",
		copy: "AES-256 TLS cipher suites, SHA-2 hashes and argon2id password hashing form the rest of the baseline.",
	},
	{
		icon: <Key />,
		title: "Revocable API tokens",
		copy: "Tokens can be read-only or expiring, are stored only as hashes, and never expose the original value again.",
	},
	{
		icon: <Package />,
		title: "Static Rust binaries",
		copy: "Release binaries are static musl builds for x86-64 and arm64 Linux, with TLS handled in Rust rather than OpenSSL.",
	},
];

const comparisonRows = [
	{
		label: "Deployment model",
		containr: "A self-hosted control plane you run on one Linux server with Docker.",
		render: "A managed cloud platform operated by Render.",
		caprover: "A self-hosted app platform running on your Docker server.",
		coolify: "A self-hosted deployment platform for Docker servers and Compose-style workloads.",
	},
	{
		label: "Packaging",
		containr:
			"One static Rust binary for the dashboard, API, proxy and service manager, plus an optional CLI.",
		render: "Hosted service; there is no server package to install.",
		caprover: "Docker-based server panel and supporting containers.",
		coolify: "Docker-based control plane and deployment components.",
	},
	{
		label: "Core abstraction",
		containr:
			"Unified services for apps, databases, queues, workers and cron jobs; groups are network boundaries.",
		render: "Managed web services, workers, static sites, cron jobs and data services.",
		caprover: "Apps with supporting databases and one-click app templates.",
		coolify: "Applications, databases and other resources across one or more servers.",
	},
	{
		label: "Best fit",
		containr:
			"Operators who want Render-like simplicity while keeping CapRover-like control of their own host.",
		render: "Teams who want the provider to run the infrastructure for them.",
		caprover: "Operators who value its established self-hosted app ecosystem.",
		coolify: "Operators who want multi-server or Compose-oriented self-hosting workflows.",
	},
];

const SectionIntro = (props: { kicker: string; title: string; copy: string }) => (
	<div>
		<p class="section-kicker">{props.kicker}</p>
		<h2 class="section-title">{props.title}</h2>
		<p class="section-copy">{props.copy}</p>
	</div>
);

const HeroPreview = () => (
	<div class="relative min-w-0" aria-hidden="true">
		<div class="absolute -inset-5 rounded-[22px] bg-accent-soft blur-2xl" />
		<div class="mock-browser relative">
			<div class="flex items-center gap-2 border-b bg-surface-2 px-3 py-2.5">
				<span class="terminal-dot bg-danger" />
				<span class="terminal-dot bg-warning" />
				<span class="terminal-dot bg-success" />
				<span class="ml-3 rounded-md border bg-surface px-2.5 py-1 font-mono text-[11px] text-fg-subtle">
					containr.example.com
				</span>
			</div>
			<div class="grid min-h-[380px] grid-cols-[76px_1fr] sm:grid-cols-[118px_1fr]">
				<div class="border-r bg-surface-2 p-3">
					<div class="mb-5 flex items-center gap-2">
						<span class="h-6 w-6 rounded-md bg-accent" />
						<span class="hidden h-2 w-12 rounded bg-border-strong sm:block" />
					</div>
					<div class="grid gap-2">
						<span class="h-7 rounded-md bg-accent-soft" />
						<span class="h-7 rounded-md border bg-surface" />
						<span class="h-7 rounded-md border bg-surface" />
						<span class="h-7 rounded-md border bg-surface" />
					</div>
				</div>
				<div class="min-w-0 p-4 sm:p-5">
					<div class="flex flex-wrap items-center justify-between gap-3">
						<div>
							<div class="mock-label">Overview</div>
							<div class="mt-1 text-lg font-semibold tracking-[-0.02em]">Services</div>
						</div>
						<div class="btn btn-accent btn-sm pointer-events-none">
							<Rocket width={13} height={13} />
							New service
						</div>
					</div>
					<div class="mt-5 grid gap-3 sm:grid-cols-3">
						<div class="rounded-lg border bg-surface-2 p-3">
							<div class="mock-label">Running</div>
							<div class="mt-2 text-xl font-semibold">8</div>
						</div>
						<div class="rounded-lg border bg-surface-2 p-3">
							<div class="mock-label">Projects</div>
							<div class="mt-2 text-xl font-semibold">3</div>
						</div>
						<div class="rounded-lg border bg-surface-2 p-3">
							<div class="mock-label">CPU</div>
							<div class="mt-2 text-xl font-semibold">24%</div>
						</div>
					</div>
					<div class="mt-4 overflow-hidden rounded-lg border">
						<div class="grid grid-cols-[minmax(0,0.9fr)_minmax(0,1.1fr)] gap-3 border-b bg-surface-2 px-3 py-2 text-[11px] font-medium text-fg-subtle sm:grid-cols-[1.2fr_.7fr_1fr]">
							<span>Name</span>
							<span class="hidden sm:block">Status</span>
							<span>Endpoint</span>
						</div>
						<div class="grid grid-cols-[minmax(0,0.9fr)_minmax(0,1.1fr)] items-center gap-3 border-b px-3 py-3 text-[12px] sm:grid-cols-[1.2fr_.7fr_1fr]">
							<span class="flex min-w-0 items-center gap-2">
								<Container width={14} height={14} class="shrink-0 text-fg-faint" />
								<span class="truncate font-medium">storefront</span>
							</span>
							<span class="hidden items-center gap-2 sm:flex">
								<i class="status-dot" />
								Running
							</span>
							<span class="truncate font-mono text-[11px] text-fg-subtle">
								storefront.example.com
							</span>
						</div>
						<div class="grid grid-cols-[minmax(0,0.9fr)_minmax(0,1.1fr)] items-center gap-3 border-b px-3 py-3 text-[12px] sm:grid-cols-[1.2fr_.7fr_1fr]">
							<span class="flex min-w-0 items-center gap-2">
								<Database width={14} height={14} class="shrink-0 text-fg-faint" />
								<span class="truncate font-medium">postgres</span>
							</span>
							<span class="hidden items-center gap-2 sm:flex">
								<i class="status-dot" />
								Running
							</span>
							<span class="truncate font-mono text-[11px] text-fg-subtle">private service</span>
						</div>
						<div class="grid grid-cols-[minmax(0,0.9fr)_minmax(0,1.1fr)] items-center gap-3 px-3 py-3 text-[12px] sm:grid-cols-[1.2fr_.7fr_1fr]">
							<span class="flex min-w-0 items-center gap-2">
								<Workflow width={14} height={14} class="shrink-0 text-fg-faint" />
								<span class="truncate font-medium">image-worker</span>
							</span>
							<span class="hidden items-center gap-2 sm:flex">
								<i class="status-dot status-dot-warning" />
								Deploying
							</span>
							<span class="truncate font-mono text-[11px] text-fg-subtle">deployment logs</span>
						</div>
					</div>
					<div class="mt-4 rounded-lg border bg-terminal-bg p-3 font-mono text-[11px] leading-5 text-zinc-300">
						<div>
							<span class="text-zinc-500">12:04:18</span> build image storefront:9f2c7d1
						</div>
						<div>
							<span class="text-zinc-500">12:04:31</span> service started, health check passed
						</div>
						<div>
							<span class="text-zinc-500">12:04:31</span> route updated with https
						</div>
					</div>
				</div>
			</div>
		</div>
	</div>
);

const Home = () => {
	const featuredApps = representativeApps(12);
	const categories = catalogCategories();

	return (
		<Layout page="home">
			<section class="hero-aura">
				<div class="hero-content mx-auto grid max-w-7xl grid-cols-1 gap-12 px-4 pt-16 pb-20 sm:px-6 lg:grid-cols-[1.02fr_.98fr] lg:items-center lg:px-8 lg:pt-24 lg:pb-28">
					<div class="min-w-0">
						<p class="eyebrow">
							<Server aria-hidden="true" />
							Self-hosted PaaS · single static Rust binary
						</p>
						<h1 class="mt-7 max-w-4xl text-[2.65rem] leading-[0.98] font-[680] tracking-[-0.06em] sm:text-6xl lg:text-[4.8rem]">
							Your own cloud platform, in one binary.
						</h1>
						<p class="mt-6 max-w-2xl text-[17px] leading-8 text-fg-muted sm:text-lg">
							containr puts a Render-style control panel on your own Linux server: deploy apps,
							databases, workers and cron jobs with domains, HTTPS, volumes, logs, metrics,
							rollbacks and one-click apps.
						</p>
						<div class="mt-8 w-full min-w-0 max-w-2xl">
							<div class="terminal-card">
								<div class="terminal-chrome">
									<span class="terminal-dot bg-danger" />
									<span class="terminal-dot bg-warning" />
									<span class="terminal-dot bg-success" />
									<span class="ml-2 font-mono text-[11px] text-zinc-500">
										install on a Linux server with Docker
									</span>
								</div>
								<div class="terminal-body">
									<div class="command-scroll text-zinc-100">
										<span class="text-zinc-500">$ </span>
										{installCommand}
									</div>
								</div>
							</div>
							<div class="mt-4 flex flex-wrap gap-3">
								<CopyButton
									value={installCommand}
									label="Copy install command"
									class="btn-lg btn-accent"
								/>
								<a href="/docs/" class="btn btn-secondary btn-lg">
									Read the docs
									<ArrowRight aria-hidden="true" />
								</a>
								<a
									href={githubUrl}
									target="_blank"
									rel="noreferrer noopener"
									class="btn btn-ghost btn-lg"
								>
									View on GitHub
									<ExternalLink aria-hidden="true" />
								</a>
							</div>
							<p class="mt-3 text-xs leading-5 text-fg-subtle">
								If this site is unavailable, use the same installer{" "}
								<a
									href={rawInstallUrl}
									target="_blank"
									rel="noreferrer noopener"
									class="underline underline-offset-2 hover:text-fg"
								>
									from GitHub
								</a>
								.
							</p>
						</div>
						<ul
							class="mt-8 flex flex-wrap gap-x-5 gap-y-2 text-sm text-fg-muted"
							aria-label="Platform facts"
						>
							<li class="flex items-center gap-2">
								<Check width={15} height={15} class="text-success" />
								Static musl binary
							</li>
							<li class="flex items-center gap-2">
								<Check width={15} height={15} class="text-success" />
								x86-64 and arm64 Linux
							</li>
							<li class="flex items-center gap-2">
								<Check width={15} height={15} class="text-success" />
								No OpenSSL dependency
							</li>
						</ul>
					</div>
					<HeroPreview />
				</div>
			</section>

			<section id="features" class="border-t py-20 sm:py-24">
				<div class="mx-auto max-w-7xl px-4 sm:px-6 lg:px-8">
					<SectionIntro
						kicker="Features"
						title="A compact control plane for the whole service lifecycle."
						copy="The dashboard stays simple, while the backend keeps the operator controls that matter on a real server."
					/>
					<div class="mt-11 grid gap-4 sm:grid-cols-2 lg:grid-cols-3">
						<For each={features}>
							{(feature) => (
								<article class="card card-hover p-5">
									<div class="feature-icon">{feature.icon}</div>
									<h3 class="mt-4 text-[16px] font-semibold tracking-[-0.015em]">
										{feature.title}
									</h3>
									<p class="mt-2 text-sm leading-6 text-fg-muted">{feature.copy}</p>
								</article>
							)}
						</For>
					</div>
				</div>
			</section>

			<section id="deploy" class="border-t bg-bg-subtle py-20 sm:py-24">
				<div class="mx-auto max-w-7xl px-4 sm:px-6 lg:px-8">
					<div class="grid gap-10 lg:grid-cols-[.85fr_1.15fr] lg:items-start">
						<div class="min-w-0 lg:sticky lg:top-24">
							<SectionIntro
								kicker="Deploy anything"
								title="Git, images, uploads and Dockerfiles all end up in the same workflow."
								copy="Every deployment has a status, build log and history. When a rollout is not right, rollback restores the stored service spec instead of only reusing an old image."
							/>
							<div class="terminal-card mt-8">
								<div class="terminal-chrome">
									<span class="terminal-dot bg-danger" />
									<span class="terminal-dot bg-warning" />
									<span class="terminal-dot bg-success" />
									<span class="ml-2 font-mono text-[11px] text-zinc-500">deploy from the cli</span>
								</div>
								<div class="terminal-body command-scroll">
									<div>
										<span class="text-zinc-500">$ </span>containr-cmd services deploy
										&lt;service-id&gt; --upload ./dist.tar.gz
									</div>
									<div>
										<span class="text-zinc-500">$ </span>containr-cmd services deploy
										&lt;service-id&gt; --dockerfile ./Dockerfile
									</div>
								</div>
							</div>
						</div>
						<div class="grid min-w-0 gap-4 sm:grid-cols-2">
							<For each={deployMethods}>
								{(method) => (
									<article class="card card-hover p-5">
										<div class="feature-icon">{method.icon}</div>
										<h3 class="mt-4 font-semibold">{method.title}</h3>
										<p class="mt-2 text-sm leading-6 text-fg-muted">{method.copy}</p>
									</article>
								)}
							</For>
							<div class="card border-accent/25 bg-accent-soft p-5 sm:col-span-2">
								<div class="flex flex-col gap-3 sm:flex-row sm:items-center">
									<div class="feature-icon border-accent/20 bg-transparent">
										<RefreshCw />
									</div>
									<div>
										<h3 class="font-semibold text-accent-soft-fg">
											Rollback is part of the deployment model.
										</h3>
										<p class="mt-1 text-sm leading-6 text-fg-muted">
											Deployment history keeps the service snapshot, so a rollback restores the
											previous configuration as well as the runtime artifact.
										</p>
									</div>
								</div>
							</div>
						</div>
					</div>
				</div>
			</section>

			<section id="apps" class="border-t py-20 sm:py-24">
				<div class="mx-auto max-w-7xl px-4 sm:px-6 lg:px-8">
					<div class="flex flex-col gap-8 lg:flex-row lg:items-end lg:justify-between">
						<SectionIntro
							kicker="One-click apps"
							title={`${catalogApps.length} real app templates, expanded into working stacks.`}
							copy="Catalog entries create the databases, volumes, config files and generated secrets an app needs, then put the services on one private project network."
						/>
						<a href="/docs/#one-click-apps" class="btn btn-secondary shrink-0">
							Read the catalog docs
							<ArrowRight aria-hidden="true" />
						</a>
					</div>
					<div class="mt-10 grid gap-6 lg:grid-cols-[270px_1fr]">
						<aside class="card h-fit p-4" aria-label="Catalog categories">
							<h3 class="text-sm font-semibold">Catalog categories</h3>
							<ul class="mt-4 grid gap-2">
								<For each={categories}>
									{(category) => (
										<li class="flex items-center justify-between gap-3 text-sm text-fg-muted">
											<span>{category.name}</span>
											<span class="badge">{category.count}</span>
										</li>
									)}
								</For>
							</ul>
						</aside>
						<div class="grid gap-4 sm:grid-cols-2 xl:grid-cols-3">
							<For each={featuredApps}>
								{(app) => (
									<article class="card card-hover p-4">
										<div class="flex items-start gap-3">
											<span class="app-logo" style={{ background: app.color }}>
												{appInitials(app.name)}
											</span>
											<div class="min-w-0">
												<h3 class="truncate font-semibold">{app.name}</h3>
												<p class="mt-0.5 text-xs text-fg-subtle">{app.category}</p>
											</div>
										</div>
										<p class="mt-3 line-clamp-2 text-sm leading-6 text-fg-muted">
											{app.description}
										</p>
									</article>
								)}
							</For>
							<div class="card flex min-h-36 flex-col justify-center border-dashed p-5 text-center sm:col-span-2 xl:col-span-3">
								<p class="text-sm text-fg-muted">
									These examples are extracted from the repository catalog at build time; no
									hand-maintained copy of the app list lives in the website.
								</p>
							</div>
						</div>
					</div>
				</div>
			</section>

			<section id="mcp" class="border-t bg-bg-subtle py-20 sm:py-24">
				<div class="mx-auto grid max-w-7xl grid-cols-1 gap-10 px-4 sm:px-6 lg:grid-cols-[.9fr_1.1fr] lg:items-center lg:px-8">
					<div>
						<SectionIntro
							kicker="MCP & API"
							title="Let assistants manage services through the same permissions as the API."
							copy="containr exposes a Streamable HTTP MCP server at /mcp. Tools are generated from the OpenAPI document, while revocable ctr_ tokens also work for REST API scripts."
						/>
						<div class="mt-8 grid gap-3 sm:grid-cols-2">
							<div class="card p-4">
								<Bot class="text-accent-soft-fg" width={19} height={19} />
								<h3 class="mt-3 font-semibold">Assistant-native operations</h3>
								<p class="mt-1.5 text-sm leading-6 text-fg-muted">
									List, create, deploy, configure, debug and delete services from Claude Code,
									Cursor, VS Code or Claude Desktop.
								</p>
							</div>
							<div class="card p-4">
								<Key class="text-accent-soft-fg" width={19} height={19} />
								<h3 class="mt-3 font-semibold">Scoped tokens</h3>
								<p class="mt-1.5 text-sm leading-6 text-fg-muted">
									Use full-access or read-only tokens, optional expiry and immediate revocation.
									Tokens cannot mint other tokens.
								</p>
							</div>
						</div>
						<a href="/docs/#mcp" class="btn btn-secondary mt-7">
							Read the MCP docs
							<ArrowRight aria-hidden="true" />
						</a>
					</div>
					<div class="terminal-card min-w-0">
						<div class="terminal-chrome">
							<span class="terminal-dot bg-danger" />
							<span class="terminal-dot bg-warning" />
							<span class="terminal-dot bg-success" />
							<span class="ml-2 font-mono text-[11px] text-zinc-500">connect claude code</span>
							<span class="ml-auto">
								<CopyButton
									value={
										'claude mcp add --transport http containr https://containr.example.com/mcp \\\n  --header "Authorization: Bearer ctr_…"'
									}
									label="Copy MCP snippet"
									compact
								/>
							</span>
						</div>
						<div class="terminal-body command-scroll text-[13px]">
							<div>
								<span class="text-zinc-500">$ </span>claude mcp add --transport http containr
								https://containr.example.com/mcp \
							</div>
							<div> --header "Authorization: Bearer ctr_…"</div>
							<div class="mt-5 text-zinc-500"># the same token works for the REST api</div>
							<div>
								<span class="text-zinc-500">$ </span>curl -H "Authorization: Bearer ctr_…" \
							</div>
							<div> https://containr.example.com/api/services</div>
						</div>
					</div>
				</div>
			</section>

			<section id="security" class="border-t py-20 sm:py-24">
				<div class="mx-auto max-w-7xl px-4 sm:px-6 lg:px-8">
					<div class="grid gap-10 lg:grid-cols-[.85fr_1.15fr] lg:items-start">
						<div>
							<SectionIntro
								kicker="Security"
								title="Post-quantum by default."
								copy="containr's current security work makes hybrid post-quantum TLS the baseline while keeping the rest of the cryptographic stack conservative and explicit."
							/>
							<div class="mt-7 rounded-xl border border-accent/25 bg-accent-soft p-4 text-sm leading-6 text-fg-muted">
								<strong class="font-semibold text-accent-soft-fg">Verify it:</strong> the system
								status API reports whether the running process offers X25519MLKEM768, so operators
								can check the actual TLS configuration instead of trusting a badge.
							</div>
						</div>
						<div class="grid gap-4 sm:grid-cols-2">
							<For each={securityPoints}>
								{(point) => (
									<article class="card card-hover p-5">
										<div class="feature-icon">{point.icon}</div>
										<h3 class="mt-4 font-semibold">{point.title}</h3>
										<p class="mt-2 text-sm leading-6 text-fg-muted">{point.copy}</p>
									</article>
								)}
							</For>
						</div>
					</div>
				</div>
			</section>

			<section id="compare" class="border-t bg-bg-subtle py-20 sm:py-24">
				<div class="mx-auto max-w-7xl px-4 sm:px-6 lg:px-8">
					<SectionIntro
						kicker="Compare"
						title="Where containr fits next to Render, CapRover and Coolify."
						copy="A positioning comparison, not an exhaustive feature matrix. These projects overlap, and their capabilities change over time."
					/>
					<div class="card mt-10 overflow-hidden">
						<div class="overflow-x-auto">
							<table class="comparison-table">
								<thead>
									<tr>
										<th scope="col">
											<span class="sr-only">Comparison area</span>
										</th>
										<th scope="col" class="comparison-containr">
											containr
										</th>
										<th scope="col">Render</th>
										<th scope="col">CapRover</th>
										<th scope="col">Coolify</th>
									</tr>
								</thead>
								<tbody>
									<For each={comparisonRows}>
										{(row) => (
											<tr>
												<th scope="row">{row.label}</th>
												<td class="comparison-containr">{row.containr}</td>
												<td>{row.render}</td>
												<td>{row.caprover}</td>
												<td>{row.coolify}</td>
											</tr>
										)}
									</For>
								</tbody>
							</table>
						</div>
					</div>
					<p class="mt-4 text-sm text-fg-subtle">
						containr is intentionally narrower than a managed cloud: it runs on infrastructure you
						control and does not try to hide that responsibility.
					</p>
				</div>
			</section>

			<section class="border-t py-20 sm:py-24">
				<div class="mx-auto max-w-4xl px-4 text-center sm:px-6 lg:px-8">
					<div class="mx-auto flex h-12 w-12 items-center justify-center rounded-xl bg-accent text-accent-fg shadow-md">
						<Cloud width={22} height={22} />
					</div>
					<h2 class="mt-6 text-4xl font-[650] tracking-[-0.045em] sm:text-5xl">
						Run your own platform.
					</h2>
					<p class="mx-auto mt-4 max-w-2xl text-base leading-7 text-fg-muted">
						Install containr on a Linux server with Docker, point it at a domain, and deploy the
						first service from the dashboard, CLI or an AI assistant.
					</p>
					<div class="mt-8 flex flex-wrap justify-center gap-3">
						<CopyButton
							value={installCommand}
							label="Copy install command"
							class="btn-lg btn-accent"
						/>
						<a
							href={githubUrl}
							target="_blank"
							rel="noreferrer noopener"
							class="btn btn-secondary btn-lg"
						>
							View on GitHub
							<ExternalLink aria-hidden="true" />
						</a>
					</div>
				</div>
			</section>
		</Layout>
	);
};

export default Home;
