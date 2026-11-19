import { createRoot } from "react-dom/client";
import { App } from "./App";
import { api } from "./api";
import "./styles.css";

// The page is transparent over the window material. Where there is none
// (Windows 10), styles.css paints a solid background that matches the title bar.
// Both are known before the first render, so the page never shows the wrong
// inset or a see-through background.
const root = document.documentElement;
Promise.all([api.platform(), api.windowMaterial()])
  .then(([platform, material]) => {
    root.dataset.platform = platform;
    root.dataset.material = material;
  })
  .finally(() => createRoot(document.getElementById("root")!).render(<App />));
