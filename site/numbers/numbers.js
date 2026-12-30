// The numbers block: totals from people who chose to share, read from the public product file.
// A number that cannot be read is hidden with its label (a card keeps its label), never 0. The page starts with none read:
// the headline box then says "not enough data yet", once.
import { readNumbers, load, NOT_ENOUGH } from "../numbers.mjs";

const root = document.documentElement;
const sec = document.getElementById("numbers");
const bar = document.getElementById("naBar");
const pose = document.getElementById("naPose");
const reduce = matchMedia("(prefers-reduced-motion: reduce)").matches;
const kinds = (window.SJ && window.SJ.kinds) || [];

// One segment for each kind of leftover, all the same width: the bar shows kinds, not sizes.
const segs = kinds.map((k) => {
	const i = document.createElement("i");
	i.style.background = k.color;
	bar.appendChild(i);
	return i;
});
const fill = (on) => segs.forEach((i) => { i.style.flexBasis = on ? `${100 / segs.length}%` : "0%"; i.className = on ? "full" : ""; });

let timers = [];
function entrance() {
	timers.forEach(clearTimeout);
	timers = [];
	if (reduce) { fill(false); bar.classList.add("ok"); pose.src = "art/happy.webp"; return; }
	fill(true);
	bar.classList.remove("ok");
	sec.querySelector(".na").classList.add("hot");
	pose.src = "art/munch.webp";
	segs.forEach((i, k) => timers.push(setTimeout(() => { i.style.flexBasis = "0%"; i.className = ""; }, 500 + k * 230)));
	timers.push(setTimeout(() => {
		bar.classList.add("ok");
		pose.src = "art/happy.webp";
		sec.querySelector(".na").classList.remove("hot");
	}, 500 + segs.length * 230 + 300));
}

function show(words) {
	for (const el of sec.querySelectorAll("[data-n]")) {
		const w = words[el.dataset.n];
		const read = w !== undefined && w !== NOT_ENOUGH;
		el.textContent = read ? w + (el.dataset.n === "gb" ? " GB" : el.dataset.unit || "") : "";
		el.classList.toggle("nd", !read);
		const line = el.closest("li");
		if (line) line.hidden = !read;
	}
	// The first of the three reach lines that shows holds them to the right.
	const reach = ["installs", "active", "users"];
	let first = true;
	for (const el of sec.querySelectorAll("[data-n]")) {
		if (!reach.includes(el.dataset.n)) continue;
		const lead = first && !el.closest("li").hidden;
		el.closest("li").classList.toggle("na-reach", lead);
		if (lead) first = false;
	}
	const listed = ["runs", "fleet", ...reach].filter((k) => words[k] !== NOT_ENOUGH);
	sec.querySelector(".na-facts").hidden = listed.length === 0;
	// An odd count of lines leaves the last one alone in a two-column row on a phone: it takes the whole row.
	const shown = [...sec.querySelectorAll(".na-facts li")].filter((li) => !li.hidden);
	shown.forEach((li, k) => li.classList.toggle("na-lone", shown.length % 2 === 1 && k === shown.length - 1));
	const lead = words.gb !== NOT_ENOUGH;
	root.dataset.state = lead ? "ready" : "empty";
	if (!lead) { fill(false); pose.src = "art/hide.webp"; return; }
	let played = false;
	const go = () => { if (!played) { played = true; entrance(); } };
	if (!("IntersectionObserver" in window)) { go(); return; }
	new IntersectionObserver((es) => { if (es[es.length - 1].isIntersecting) go(); }, { rootMargin: "0px 0px -30% 0px" }).observe(sec);
}

show(readNumbers(null));
load().then((file) => show(readNumbers(file)));
