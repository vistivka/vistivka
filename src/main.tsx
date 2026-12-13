import ReactDOM from "react-dom/client";
import App from "./App";
import "./styles.css";
import { nativeMenuWanted } from "./components/ContextMenu";

// The WebView's own right-click menu (Back, Reload, Print…) is kept only where
// it helps: text fields and selected text.
document.addEventListener("contextmenu", (e) => {
  if (!nativeMenuWanted(e)) e.preventDefault();
});

ReactDOM.createRoot(document.getElementById("root")!).render(<App />);
