/* @refresh reload */
import { render } from "solid-js/web";
import Changelog from "./pages/Changelog";
import Docs from "./pages/Docs";
import Home from "./pages/Home";
import "./index.css";

const root = document.getElementById("root");
if (!root) throw new Error("missing #root element");

const page = root.dataset.page ?? "home";

render(() => {
	if (page === "docs") return <Docs />;
	if (page === "changelog") return <Changelog />;
	return <Home />;
}, root);
