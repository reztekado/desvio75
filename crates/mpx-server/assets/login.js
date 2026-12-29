// Page for the password.

const byId = (id) => document.getElementById(id);

byId("login").onsubmit = async (event) => {
  event.preventDefault();
  const button = event.submitter;
  button.disabled = true;
  try {
    const answer = await fetch("/login", { method: "POST", body: JSON.stringify({ password: byId("password").value }) });
    if (answer.ok) {
      location.reload();
      return;
    }
    byId("message").textContent = await answer.text();
  } catch {
    byId("message").textContent = "There is no connection to the program.";
  }
  byId("message").hidden = false;
  button.disabled = false;
};
