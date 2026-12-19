import { connect } from "./cdp.mjs";

const [port, action, seconds = "20"] = process.argv.slice(2);
const { send, page, evaluate, close } = await connect(port);
const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));
async function until(what, expression, timeout = 30_000) {
  const start = Date.now();
  while (Date.now() - start < timeout) {
    if (await evaluate(expression)) return;
    await sleep(100);
  }
  throw new Error(`${what} : rien après ${timeout} ms`);
}
const gesture = async (expression) => {
  const { result } = await send("Runtime.evaluate", { expression, awaitPromise: true, userGesture: true });
  if (result.exceptionDetails) throw new Error(result.exceptionDetails.exception?.description ?? result.exceptionDetails.text);
};
const toggle = () => gesture("document.querySelector('button[aria-keyshortcuts=\"Space\"]').click()");

if (action === "open") {
  await until("app", "document.querySelectorAll('nav button').length > 0");
  await page(() => [...document.querySelectorAll("nav button")].find((button) => /Galerie|Gallery/.test(button.textContent))?.click());
  await until("galerie", "document.querySelectorAll('[data-clip]').length > 0");
  await evaluate("document.querySelector('[data-clip]').click(), true");
  await until("lecteur", "document.querySelector('video')?.readyState >= 2 && document.querySelectorAll('.track-lane').length === 2");
  await sleep(1500);
  await page(() => Object.assign(document.querySelector("video").style, { position: "fixed", inset: "0", width: "100vw", height: "100vh", maxWidth: "none", maxHeight: "none", zIndex: "9999" }));
} else {
  await evaluate("document.querySelector('video').currentTime = 0, true");
  await until("retour au début", "!document.querySelector('video').seeking");
  await toggle();
  await until("lecture", "!document.querySelector('video').paused");
  await sleep(Number(seconds) * 1000);
  await toggle();
}
close();
