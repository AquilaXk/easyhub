import { formatStarCount } from '../../data/github-stars';

type StepTask = () => boolean;

const damp = (current: number, goal: number, factor: number): number =>
	current + (goal - current) * factor;

class FrameScheduler {
	private readonly active = new Set<StepTask>();
	private handle = 0;
	private readonly tearDowns: (() => void)[] = [];

	constructor(
		private readonly docEl: HTMLElement,
		private readonly reducedQuery: MediaQueryList,
	) {}

	schedule(task: StepTask): void {
		if (this.reducedQuery.matches) return;
		this.active.add(task);
		if (this.handle === 0) {
			this.handle = requestAnimationFrame(this.runFrame);
		}
	}

	onReducedMotion(cleanup: () => void): void {
		this.tearDowns.push(cleanup);
	}

	disableAll(): void {
		cancelAnimationFrame(this.handle);
		this.handle = 0;
		this.active.clear();
		this.docEl.classList.remove('cl-motion');
		for (const fn of this.tearDowns) fn();
	}

	private runFrame = (): void => {
		this.handle = 0;
		for (const task of this.active) {
			if (!task()) this.active.delete(task);
		}
		if (this.active.size > 0) {
			this.handle = requestAnimationFrame(this.runFrame);
		}
	};
}

function setupScrollReveals(
	docEl: HTMLElement,
	reducedQuery: MediaQueryList,
	scheduler: FrameScheduler,
): void {
	if (reducedQuery.matches) return;
	docEl.classList.add('cl-motion');

	const staggeredGroups: readonly [string, number][] = [
		['.lp-download-sub, .lp-download-version, .lp-dl-more, .lp-dl-foot', 0.08],
		['.lp-dl-grid > .lp-dl-card', 0.08],
		['.lp-bench-stage, .lp-scrub-caption', 0.1],
		['.lp-grid > .lp-cell', 0.07],
		['.lp-github-row', 0],
		['.lp-next-grid > .lp-next-col', 0.07],
		['.lp-disclaimer', 0],
	];

	for (const [selector, stepSec] of staggeredGroups) {
		document.querySelectorAll<HTMLElement>(selector).forEach((el, index) => {
			el.dataset.reveal = '';
			el.style.setProperty('--rd', `${(index * stepSec).toFixed(2)}s`);
		});
	}

	const headings = document.querySelectorAll<HTMLElement>(
		'.lp-download-title, .lp-bento-title, .lp-scrub-title, .lp-next h2',
	);
	for (const heading of headings) {
		const original = heading.textContent ?? '';
		heading.setAttribute('aria-label', original);
		heading.textContent = '';
		let wordIndex = 0;
		for (const segment of original.split(/(\s+)/)) {
			if (/^\s+$/.test(segment)) {
				heading.append(segment);
				continue;
			}
			const token = document.createElement('span');
			token.className = 'eh-word';
			token.setAttribute('aria-hidden', 'true');
			token.style.setProperty('--wd', `${(wordIndex * 0.045).toFixed(3)}s`);
			token.textContent = segment;
			heading.append(token);
			wordIndex += 1;
		}
		heading.dataset.reveal = '';
	}

	const observer = new IntersectionObserver(
		(entries) => {
			for (const entry of entries) {
				if (!entry.isIntersecting) continue;
				entry.target.classList.add('is-in');
				observer.unobserve(entry.target);
			}
		},
		{ rootMargin: '0px 0px -80px 0px' },
	);
	document.querySelectorAll('[data-reveal]').forEach((el) => {
		observer.observe(el);
	});
	scheduler.onReducedMotion(() => observer.disconnect());
}

function setupHeroDepth(
	reducedQuery: MediaQueryList,
	hasFinePointer: boolean,
	scheduler: FrameScheduler,
): void {
	const hero = document.querySelector<HTMLElement>('.lp-hero-field');
	if (!hero) return;

	const goal = { x: 0, y: 0, scroll: 0 };
	const state = { x: 0, y: 0, scroll: 0 };

	scheduler.onReducedMotion(() => {
		goal.x = goal.y = goal.scroll = 0;
		state.x = state.y = state.scroll = 0;
		hero.style.removeProperty('--px');
		hero.style.removeProperty('--py');
		hero.style.removeProperty('--sy');
	});

	const step: StepTask = () => {
		state.x = damp(state.x, goal.x, 0.06);
		state.y = damp(state.y, goal.y, 0.06);
		state.scroll = damp(state.scroll, goal.scroll, 0.12);
		hero.style.setProperty('--px', state.x.toFixed(4));
		hero.style.setProperty('--py', state.y.toFixed(4));
		hero.style.setProperty('--sy', state.scroll.toFixed(4));
		return (
			Math.abs(state.x - goal.x) +
				Math.abs(state.y - goal.y) +
				Math.abs(state.scroll - goal.scroll) >
			0.0005
		);
	};

	if (hasFinePointer) {
		hero.addEventListener('pointermove', (event) => {
			if (reducedQuery.matches) return;
			const box = hero.getBoundingClientRect();
			goal.x = ((event.clientX - box.left) / box.width) * 2 - 1;
			goal.y = ((event.clientY - box.top) / box.height) * 2 - 1;
			scheduler.schedule(step);
		});
		hero.addEventListener('pointerleave', () => {
			goal.x = 0;
			goal.y = 0;
			scheduler.schedule(step);
		});
	}

	const updateScroll = () => {
		if (reducedQuery.matches) return;
		const box = hero.getBoundingClientRect();
		goal.scroll = Math.min(1, Math.max(0, -box.top / Math.max(1, box.height)));
		scheduler.schedule(step);
	};
	addEventListener('scroll', updateScroll, { passive: true });
	updateScroll();
}

function setupPointerPolish(
	reducedQuery: MediaQueryList,
	hasFinePointer: boolean,
	scheduler: FrameScheduler,
): void {
	if (!hasFinePointer) return;

	for (const cell of document.querySelectorAll<HTMLElement>('.lp-cell')) {
		scheduler.onReducedMotion(() => cell.style.removeProperty('--mx'));
		cell.addEventListener('pointermove', (event) => {
			if (reducedQuery.matches) return;
			const box = cell.getBoundingClientRect();
			const pct = ((event.clientX - box.left) / box.width) * 100;
			cell.style.setProperty('--mx', `${pct.toFixed(1)}%`);
		});
		cell.addEventListener('pointerleave', () => cell.style.removeProperty('--mx'));
	}

	for (const btn of document.querySelectorAll<HTMLElement>(
		'.lp-btn-primary, .lp-btn-ghost, .lp-github-cta',
	)) {
		const goal = { x: 0, y: 0 };
		const state = { x: 0, y: 0 };
		scheduler.onReducedMotion(() => {
			goal.x = goal.y = state.x = state.y = 0;
			btn.style.removeProperty('--mgx');
			btn.style.removeProperty('--mgy');
		});
		const step: StepTask = () => {
			state.x = damp(state.x, goal.x, 0.18);
			state.y = damp(state.y, goal.y, 0.18);
			btn.style.setProperty('--mgx', `${state.x.toFixed(2)}px`);
			btn.style.setProperty('--mgy', `${state.y.toFixed(2)}px`);
			return Math.abs(state.x - goal.x) + Math.abs(state.y - goal.y) > 0.05;
		};
		btn.addEventListener('pointermove', (event) => {
			if (reducedQuery.matches) return;
			const box = btn.getBoundingClientRect();
			goal.x = (event.clientX - (box.left + box.width / 2)) * 0.18;
			goal.y = (event.clientY - (box.top + box.height / 2)) * 0.3;
			scheduler.schedule(step);
		});
		btn.addEventListener('pointerleave', () => {
			goal.x = 0;
			goal.y = 0;
			scheduler.schedule(step);
		});
	}
}

function setupHeadlineRoll(reducedQuery: MediaQueryList): void {
	const drum = document.querySelector<HTMLElement>('.lp-drum');
	if (!drum) return;
	const faces = Array.from(drum.querySelectorAll<HTMLElement>('.lp-drum-spin .lp-drum-face')).slice(
		0,
		2,
	);
	if (faces.length < 2) return;

	const track = document.createElement('span');
	track.className = 'lp-roll';
	track.setAttribute('aria-hidden', 'true');

	const words = faces.map((face, idx) => {
		const span = document.createElement('span');
		span.className = `lp-roll-word ${face.className.replace('lp-drum-face', '').trim()}`;
		span.textContent = face.textContent;
		if (idx === 0) span.classList.add('is-on');
		track.append(span);
		return span;
	});

	drum.querySelector('.lp-drum-spin')?.replaceWith(track);
	drum.classList.add('lp-drum-js');

	let activeIdx = 0;
	const fitWidth = () => {
		if (reducedQuery.matches) return;
		track.style.width = `${words[activeIdx].getBoundingClientRect().width}px`;
	};
	fitWidth();
	document.fonts?.ready.then(fitWidth, () => undefined);
	addEventListener('resize', fitWidth, { passive: true });

	const INTERVAL_MS = 2600;
	let intervalId: ReturnType<typeof setInterval> | undefined;
	let settleTimer: ReturnType<typeof setTimeout> | undefined;

	const stepWord = () => {
		if (document.hidden) return;
		const outgoing = words[activeIdx];
		activeIdx = (activeIdx + 1) % words.length;
		const incoming = words[activeIdx];
		outgoing.classList.remove('is-on');
		outgoing.classList.add('is-out');
		incoming.classList.remove('is-out');
		incoming.classList.add('is-on');
		fitWidth();
		clearTimeout(settleTimer);
		settleTimer = setTimeout(() => outgoing.classList.remove('is-out'), 700);
	};

	const syncTimer = () => {
		clearInterval(intervalId);
		clearTimeout(settleTimer);
		intervalId = undefined;
		for (const word of words) word.classList.remove('is-out');
		if (!reducedQuery.matches) {
			fitWidth();
			intervalId = setInterval(stepWord, INTERVAL_MS);
		}
	};

	reducedQuery.addEventListener('change', syncTimer);
	syncTimer();
}

function setupFooterStarCounter(
	reducedQuery: MediaQueryList,
	scheduler: FrameScheduler,
): void {
	const el = document.querySelector<HTMLElement>('.lp-github-cta [data-gh-stars]');
	const targetTotal = Number(el?.dataset.ghStars);
	if (!el || !Number.isFinite(targetTotal) || targetTotal <= 0 || reducedQuery.matches) return;

	const finalLabel = (el.textContent ?? '').trim();
	let rafId = 0;

	const observer = new IntersectionObserver(
		(entries) => {
			if (!entries.some((entry) => entry.isIntersecting)) return;
			observer.disconnect();
			if (reducedQuery.matches) return;

			const startedAt = performance.now();
			const DURATION_MS = 1600;
			const animate = (now: number) => {
				const progress = Math.min(1, (now - startedAt) / DURATION_MS);
				if (progress >= 1) {
					el.textContent = finalLabel;
					return;
				}
				const eased = 1 - 2 ** (-10 * progress);
				el.textContent = formatStarCount(Math.round(targetTotal * eased));
				rafId = requestAnimationFrame(animate);
			};
			rafId = requestAnimationFrame(animate);
		},
		{ threshold: 0.6 },
	);

	observer.observe(el);
	scheduler.onReducedMotion(() => {
		observer.disconnect();
		cancelAnimationFrame(rafId);
		el.textContent = finalLabel;
	});
}

export function initLandingMotion(): void {
	const docEl = document.documentElement;
	const reducedQuery = matchMedia('(prefers-reduced-motion: reduce)');
	const hasFinePointer = matchMedia('(hover: hover) and (pointer: fine)').matches;

	const scheduler = new FrameScheduler(docEl, reducedQuery);
	reducedQuery.addEventListener('change', () => {
		if (reducedQuery.matches) scheduler.disableAll();
	});

	setupScrollReveals(docEl, reducedQuery, scheduler);
	setupHeroDepth(reducedQuery, hasFinePointer, scheduler);
	setupPointerPolish(reducedQuery, hasFinePointer, scheduler);
	setupHeadlineRoll(reducedQuery);
	setupFooterStarCounter(reducedQuery, scheduler);
}
