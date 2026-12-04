import type { Component } from "solid-js";

const Markdown: Component<{ html: string; class?: string }> = (props) => (
	<div class={props.class ?? "markdown-body"} innerHTML={props.html} />
);

export default Markdown;
