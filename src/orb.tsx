import React from "react";
import ReactDOM from "react-dom/client";
import { OrbWidget } from "./components/OrbWidget";
import "./index.css";

ReactDOM.createRoot(document.getElementById("root") as HTMLElement).render(
  <React.StrictMode>
    <OrbWidget />
  </React.StrictMode>
);
