import type { ParentComponent } from "solid-js";
import SiteFooter from "./SiteFooter";
import SiteHeader from "./SiteHeader";

const Layout: ParentComponent<{ page: string }> = (props) => (
	<div class="flex min-h-screen flex-col">
		<a href="#main-content" class="skip-link">
			Skip to main content
		</a>
		<SiteHeader page={props.page} />
		<main id="main-content" class="flex-1">
			{props.children}
		</main>
		<SiteFooter />
	</div>
);

export default Layout;
