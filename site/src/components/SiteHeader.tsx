import ExternalLink from "lucide-solid/icons/external-link";
import Menu from "lucide-solid/icons/menu";
import X from "lucide-solid/icons/x";
import { createSignal, For } from "solid-js";
import { cx } from "../lib/cx";
import SiteLogo from "./SiteLogo";
import ThemeToggle from "./ThemeToggle";

const links = [
	{ href: "/#features", label: "Features" },
	{ href: "/#deploy", label: "Deploy" },
	{ href: "/#apps", label: "Apps" },
	{ href: "/#mcp", label: "MCP & API" },
	{ href: "/#security", label: "Security" },
	{ href: "/docs/", label: "Docs", page: "docs" },
	{ href: "/changelog/", label: "Changelog", page: "changelog" },
];

const githubUrl = "https://github.com/suryavirkapur/containr";

const SiteHeader = (props: { page: string }) => {
	const [open, setOpen] = createSignal(false);

	return (
		<header class="sticky top-0 z-50 border-b bg-bg/88 backdrop-blur-xl">
			<nav
				aria-label="Main navigation"
				class="mx-auto flex h-16 max-w-7xl items-center gap-3 px-4 sm:px-6 lg:px-8"
			>
				<a
					href="/"
					class="flex min-w-0 items-center gap-2.5 rounded-md font-semibold tracking-[-0.02em]"
					aria-label="containr home"
				>
					<SiteLogo />
					<span class="text-[17px]">containr</span>
				</a>
				<div class="ml-4 hidden items-center gap-0.5 lg:flex">
					<For each={links}>
						{(link) => (
							<a
								href={link.href}
								class={cx("nav-link", link.page === props.page && "nav-link-active")}
								aria-current={link.page === props.page ? "page" : undefined}
							>
								{link.label}
							</a>
						)}
					</For>
				</div>
				<div class="ml-auto flex items-center gap-1.5">
					<a
						href={githubUrl}
						target="_blank"
						rel="noreferrer noopener"
						class="btn btn-secondary btn-sm hidden sm:inline-flex"
					>
						GitHub
						<ExternalLink aria-hidden="true" />
					</a>
					<ThemeToggle />
					<button
						type="button"
						class="icon-button lg:hidden"
						aria-label={open() ? "Close navigation menu" : "Open navigation menu"}
						aria-expanded={open()}
						aria-controls="mobile-navigation"
						onClick={() => setOpen(!open())}
					>
						{open() ? <X /> : <Menu />}
					</button>
				</div>
			</nav>
			<div
				id="mobile-navigation"
				class={cx("border-t bg-bg px-4 py-3 shadow-md lg:hidden", open() ? "block" : "hidden")}
			>
				<div class="mx-auto grid max-w-7xl gap-1">
					<For each={links}>
						{(link) => (
							<a
								href={link.href}
								class={cx("nav-link min-h-10", link.page === props.page && "nav-link-active")}
								aria-current={link.page === props.page ? "page" : undefined}
								onClick={() => setOpen(false)}
							>
								{link.label}
							</a>
						)}
					</For>
					<a
						href={githubUrl}
						target="_blank"
						rel="noreferrer noopener"
						class="nav-link min-h-10 sm:hidden"
					>
						GitHub
						<ExternalLink aria-hidden="true" class="ml-1" />
					</a>
				</div>
			</div>
		</header>
	);
};

export default SiteHeader;
