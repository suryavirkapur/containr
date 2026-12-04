import apps from "virtual:containr-catalog";

export type CatalogApp = {
	id: string;
	name: string;
	description: string;
	category: string;
	color: string;
	website: string;
};

export const catalogApps = apps as CatalogApp[];

export const catalogCategories = () => {
	const categories = new Map<string, number>();
	for (const app of catalogApps)
		categories.set(app.category, (categories.get(app.category) ?? 0) + 1);
	return [...categories.entries()].map(([name, count]) => ({ name, count }));
};

/** broad sample without hard-coding names: round-robin one app per category. */
export const representativeApps = (limit: number) => {
	const byCategory = new Map<string, CatalogApp[]>();
	for (const app of catalogApps) {
		const list = byCategory.get(app.category) ?? [];
		list.push(app);
		byCategory.set(app.category, list);
	}
	const groups = [...byCategory.values()];
	const selected: CatalogApp[] = [];
	let index = 0;
	while (selected.length < Math.min(limit, catalogApps.length)) {
		let added = false;
		for (const group of groups) {
			const app = group[index];
			if (app) {
				selected.push(app);
				added = true;
				if (selected.length >= limit) break;
			}
		}
		if (!added) break;
		index += 1;
	}
	return selected;
};

export const appInitials = (name: string) => {
	const words = name
		.replace(/\((.*?)\)/g, "")
		.split(/[\s-]+/)
		.filter(Boolean);
	if (words.length === 1) return words[0].slice(0, 2).toUpperCase();
	return words
		.slice(0, 2)
		.map((word) => word[0])
		.join("")
		.toUpperCase();
};
