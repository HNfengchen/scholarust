import React from "react";
import ReactDOM from "react-dom/client";
import App from "./App";
import TranslatePopup from "./TranslatePopup";
import "./styles.css";

const isTranslatePopup =
  new URLSearchParams(window.location.search).get("window") === "translate-popup";

if (isTranslatePopup) {
  document.documentElement.classList.add("popup-window");
  document.body.classList.add("popup-window");
}

ReactDOM.createRoot(document.getElementById("root")!).render(
  <React.StrictMode>
    {isTranslatePopup ? <TranslatePopup /> : <App />}
  </React.StrictMode>,
);