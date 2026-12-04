import { createUniqueId } from "solid-js";

const SiteLogo = () => {
	const gradientId = `containr-site-logo-${createUniqueId()}`;
	return (
		<svg width="28" height="28" viewBox="0 0 32 32" fill="none" aria-hidden="true" class="shrink-0">
			<defs>
				<linearGradient
					id={gradientId}
					x1="0"
					y1="0"
					x2="32"
					y2="32"
					gradientUnits="userSpaceOnUse"
				>
					<stop stop-color="#8b88ff" />
					<stop offset="1" stop-color="#4f46e5" />
				</linearGradient>
			</defs>
			<rect width="32" height="32" rx="8" fill={`url(#${gradientId})`} />
			<rect x="8" y="8" width="16" height="4.5" rx="1.5" fill="#fff" />
			<rect x="8" y="13.75" width="9" height="4.5" rx="1.5" fill="#fff" fill-opacity=".72" />
			<rect x="8" y="19.5" width="16" height="4.5" rx="1.5" fill="#fff" />
		</svg>
	);
};

export default SiteLogo;
