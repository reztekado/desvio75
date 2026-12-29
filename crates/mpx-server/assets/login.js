// Page for the password.

const byId = (id) => document.getElementById(id);

/** Shows the remaining time on the button, which operates again after it. */
function wait(button, seconds) {
  const end = Date.now() + 1000 * seconds;
  const show = () => {
    const rest = Math.ceil((end - Date.now()) / 1000);
    button.disabled = rest > 0;
    button.textContent = rest > 0 ? `Wait ${rest} s` : "Log in";
    if (rest > 0) setTimeout(show, 250);
    else if (seconds > 0) byId("message").hidden = true;
  };
  show();
}

byId("login").onsubmit = async (event) => {
  event.preventDefault();
  const button = event.submitter;
  let seconds = 0;
  button.disabled = true;
  try {
    const answer = await fetch("/login", { method: "POST", body: JSON.stringify({ password: byId("password").value }) });
    if (answer.ok) {
      location.reload();
      return;
    }
    seconds = Number(answer.headers.get("Retry-After"));
    byId("message").textContent = await answer.text();
  } catch {
    byId("message").textContent = "There is no connection to the program.";
  }
  byId("message").hidden = false;
  wait(button, seconds);
};
