/// <reference types="vite/client" />

declare module "virtual:containr-catalog" {
	export type CatalogApp = {
		id: string;
		name: string;
		description: string;
		category: string;
		color: string;
		website: string;
	};
	const apps: CatalogApp[];
	export default apps;
}
