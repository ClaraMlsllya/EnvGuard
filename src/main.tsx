import React from "react";
import ReactDOM from "react-dom/client";
import { App } from "./App";
import { applyThemeMode, getStoredThemeMode } from "./theme";
import "./index.css";

// Synchronously apply cached/system theme before first paint (CSP-safe, zero flash);
// native window theme is initialized by Rust setup() and synced once EnvSnapshot arrives.
applyThemeMode(getStoredThemeMode(), { persistStorage: false, syncNative: false });

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <App />
  </React.StrictMode>
);
