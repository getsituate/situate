import { createApp } from "vue";
import App from "./App.vue";
import "./brand/theme.css";
import "./style.css";

function mount() {
  const app = createApp(App);
  app.mount("#app");
  window.addEventListener("pagehide", () => app.unmount(), { once: true });
}
mount();
window.addEventListener("pageshow", (event) => {
  if (event.persisted) mount();
});
