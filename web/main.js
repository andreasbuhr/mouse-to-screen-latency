// Starts the WebAssembly module. Everything else is written in Rust.
import init from "./app.js";
import base64 from "./app_wasm.js";

const bytes = Uint8Array.from(atob(base64), (c) => c.charCodeAt(0));
init({ module_or_path: bytes }).catch((error) => {
  document.getElementById("instruction").textContent =
    `This browser cannot run the measurement: ${error}`;
});
