const list = document.querySelector("#list");
const row = document.querySelector("#row");
const count = document.querySelector("#count");
const error = document.querySelector("#error");
const form = document.querySelector("#add");

async function api(method, path, body) {
  let res;
  try {
    res = await fetch("/api/todos" + path, {
      method,
      headers: body ? { "Content-Type": "application/json" } : {},
      body: body && JSON.stringify(body),
    });
  } catch {
    throw new Error("Không kết nối được máy chủ. Kiểm tra chương trình còn chạy rồi thử lại.");
  }
  const data = res.status === 204 ? null : await res.json().catch(() => null);
  if (!res.ok) throw new Error(data?.loi ?? `Máy chủ trả lỗi ${res.status}.`);
  return data;
}

async function attempt(action) {
  try {
    await action();
    error.hidden = true;
    return true;
  } catch (e) {
    error.textContent = e.message;
    error.hidden = false;
    return false;
  }
}

function summarize() {
  const boxes = [...list.querySelectorAll(".done")];
  const left = boxes.filter((b) => !b.checked).length;
  count.textContent = boxes.length === 0 ? "Chưa có việc nào" : left === 0 ? "Đã xong hết" : `Còn ${left} việc`;
}

function render(todo) {
  const li = row.content.firstElementChild.cloneNode(true);
  const [done, name, remove] = li.children;
  let title = todo.title;
  const label = () => {
    name.value = title;
    name.setAttribute("aria-label", "Sửa tên: " + title);
    done.setAttribute("aria-label", "Đã xong: " + title);
    remove.setAttribute("aria-label", "Xóa: " + title);
  };
  done.checked = todo.done;
  label();
  done.addEventListener("change", async () => {
    if (!await attempt(() => api("PUT", "/" + todo.id, { done: done.checked }))) done.checked = !done.checked;
    summarize();
  });
  name.addEventListener("change", async () => {
    await attempt(async () => { title = (await api("PUT", "/" + todo.id, { title: name.value })).title; });
    label();
  });
  name.addEventListener("keydown", (e) => { if (e.key === "Enter") name.blur(); });
  remove.addEventListener("click", async () => {
    if (await attempt(() => api("DELETE", "/" + todo.id))) {
      const next = li.nextElementSibling ?? li.previousElementSibling;
      li.remove();
      (next?.querySelector(".remove") ?? form.elements.title).focus();
      summarize();
    }
  });
  return li;
}

form.addEventListener("submit", async (e) => {
  e.preventDefault();
  const input = form.elements.title;
  if (await attempt(async () => list.prepend(render(await api("POST", "", { title: input.value }))))) {
    input.value = "";
    summarize();
  }
  input.focus();
});

attempt(async () => list.replaceChildren(...(await api("GET", "")).map(render))).then((ok) => ok ? summarize() : count.textContent = "");
