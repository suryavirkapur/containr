import Moon from "lucide-solid/icons/moon";
import Sun from "lucide-solid/icons/sun";
import { createSignal, onCleanup, onMount } from "solid-js";

const storageKey = "containr-site-theme";

const ThemeToggle = () => {
	const [dark, setDark] = createSignal(document.documentElement.classList.contains("dark"));

	const apply = (value: boolean, remember: boolean) => {
		setDark(value);
		document.documentElement.classList.toggle("dark", value);
		if (remember) localStorage.setItem(storageKey, value ? "dark" : "light");
	};

	onMount(() => {
		const media = window.matchMedia("(prefers-color-scheme: dark)");
		const followSystem = () => {
			if (!localStorage.getItem(storageKey)) apply(media.matches, false);
		};
		media.addEventListener("change", followSystem);
		onCleanup(() => media.removeEventListener("change", followSystem));
	});

	return (
		<button
			type="button"
			class="icon-button"
			aria-label={dark() ? "Switch to light mode" : "Switch to dark mode"}
			title={dark() ? "Switch to light mode" : "Switch to dark mode"}
			onClick={() => apply(!dark(), true)}
		>
			{dark() ? <Sun /> : <Moon />}
		</button>
	);
};

export default ThemeToggle;
