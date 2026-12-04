import Check from "lucide-solid/icons/check";
import Copy from "lucide-solid/icons/copy";
import { type Component, createSignal, onCleanup } from "solid-js";
import { cx } from "../lib/cx";

const copyText = async (value: string) => {
	if (navigator.clipboard?.writeText) {
		await navigator.clipboard.writeText(value);
		return;
	}
	const textarea = document.createElement("textarea");
	textarea.value = value;
	textarea.setAttribute("readonly", "");
	textarea.style.position = "fixed";
	textarea.style.opacity = "0";
	document.body.appendChild(textarea);
	textarea.select();
	document.execCommand("copy");
	textarea.remove();
};

const CopyButton: Component<{
	value: string;
	label?: string;
	class?: string;
	compact?: boolean;
}> = (props) => {
	const [copied, setCopied] = createSignal(false);
	let timeout: number | undefined;

	onCleanup(() => window.clearTimeout(timeout));

	const copy = async () => {
		try {
			await copyText(props.value);
			setCopied(true);
			window.clearTimeout(timeout);
			timeout = window.setTimeout(() => setCopied(false), 1800);
		} catch {
			setCopied(false);
		}
	};

	return (
		<button
			type="button"
			class={cx("btn btn-secondary", props.compact ? "btn-sm" : undefined, props.class)}
			onClick={copy}
			aria-label={props.label ?? `Copy ${props.value}`}
		>
			{copied() ? <Check aria-hidden="true" /> : <Copy aria-hidden="true" />}
			<span>{copied() ? "Copied" : (props.label ?? "Copy")}</span>
		</button>
	);
};

export default CopyButton;
