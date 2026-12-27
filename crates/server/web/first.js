// Says why there is nothing to see where a script stops before there is, in words any browser understands.
addEventListener("error", function (event) {
  if (document.body && document.body.className.indexOf("there") >= 0) return;
  document.getElementById("away").textContent = event.message
    ? "This page does not work in this browser: " + event.message
    : "A part of this page did not arrive. Open it again.";
}, true);
