const docEl = document.documentElement;

export function initNavigationMenus(): void {
	const triggers = Array.from(
		document.querySelectorAll<HTMLButtonElement>('.glass-nav .nav-link[aria-haspopup], .lp-menu-btn'),
	);
	const desktopItems = Array.from(document.querySelectorAll<HTMLElement>('.glass-nav .nav-item'));
	const mobileTrigger = document.querySelector<HTMLButtonElement>('.lp-menu-btn');

	const collapseMenus = (keepOpen?: HTMLButtonElement) => {
		for (const trigger of triggers) {
			if (trigger !== keepOpen) trigger.setAttribute('aria-expanded', 'false');
		}
	};

	const focusWhenVisible = (link: HTMLAnchorElement | undefined, container: HTMLElement | null) => {
		if (!link) return;
		let remaining = 20;
		const tryFocus = () => {
			if (!container || getComputedStyle(container).visibility === 'visible') {
				link.focus();
				return;
			}
			if (remaining-- > 0) requestAnimationFrame(tryFocus);
		};
		tryFocus();
	};

	for (const item of desktopItems) {
		item.addEventListener('pointerleave', () => delete item.dataset.navDismissed);
		item.addEventListener('focusout', (event) => {
			if (!(event.relatedTarget instanceof Node) || !item.contains(event.relatedTarget)) {
				delete item.dataset.navDismissed;
			}
		});
	}

	for (const trigger of triggers) {
		const navItem = trigger.closest<HTMLElement>('.nav-item');
		trigger.addEventListener('click', () => {
			if (navItem) delete navItem.dataset.navDismissed;
			const nextOpen = trigger.getAttribute('aria-expanded') !== 'true';
			collapseMenus(trigger);
			trigger.setAttribute('aria-expanded', String(nextOpen));
		});

		if (!navItem) continue;
		const drop = navItem.querySelector<HTMLElement>('.nav-drop');
		const panel = navItem.querySelector<HTMLElement>('.nav-panel');
		const panelLinks = Array.from(panel?.querySelectorAll<HTMLAnchorElement>('a') ?? []);

		trigger.addEventListener('keydown', (event) => {
			if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
			event.preventDefault();
			delete navItem.dataset.navDismissed;
			collapseMenus(trigger);
			trigger.setAttribute('aria-expanded', 'true');
			const target = event.key === 'ArrowDown' ? panelLinks[0] : panelLinks[panelLinks.length - 1];
			focusWhenVisible(target, drop);
		});

		panel?.addEventListener('keydown', (event) => {
			if (panelLinks.length === 0) return;
			const currentIndex = panelLinks.indexOf(document.activeElement as HTMLAnchorElement);
			let nextIndex = -1;
			switch (event.key) {
				case 'ArrowDown':
					nextIndex = (currentIndex + 1) % panelLinks.length;
					break;
				case 'ArrowUp':
					nextIndex = (currentIndex - 1 + panelLinks.length) % panelLinks.length;
					break;
				case 'Home':
					nextIndex = 0;
					break;
				case 'End':
					nextIndex = panelLinks.length - 1;
					break;
				default:
					return;
			}
			event.preventDefault();
			panelLinks[nextIndex]?.focus();
		});
	}

	document.addEventListener('click', (event) => {
		if (!(event.target instanceof Element) || !event.target.closest('.glass-nav, .lp-menu')) {
			collapseMenus();
		}
	});

	document.addEventListener('keydown', (event) => {
		if (event.key !== 'Escape') return;
		const focused = document.activeElement;
		const focusedNavItem = focused instanceof Element ? focused.closest<HTMLElement>('.glass-nav .nav-item') : null;
		const focusedTrigger = focusedNavItem?.querySelector<HTMLButtonElement>(':scope > .nav-link[aria-haspopup]');
		const wasInsideMobileMenu =
			mobileTrigger?.getAttribute('aria-expanded') === 'true' &&
			Boolean(mobileTrigger.parentElement?.contains(focused));

		collapseMenus();

		if (focusedNavItem && focusedTrigger) {
			focusedNavItem.dataset.navDismissed = '';
			focusedTrigger.focus();
			return;
		}
		if (wasInsideMobileMenu) mobileTrigger?.focus();
	});

	if (mobileTrigger) {
		const menuRoot = mobileTrigger.parentElement;
		menuRoot?.addEventListener('focusout', (event) => {
			// Clicking empty space inside the full-screen drawer yields relatedTarget === null;
			// only close when focus explicitly moves to an element outside the menu.
			if (
				mobileTrigger.getAttribute('aria-expanded') === 'true' &&
				event.relatedTarget instanceof Node &&
				!menuRoot.contains(event.relatedTarget)
			) {
				collapseMenus();
			}
		});
		new MutationObserver(() => {
			docEl.style.overflow = mobileTrigger.getAttribute('aria-expanded') === 'true' ? 'hidden' : '';
		}).observe(mobileTrigger, { attributeFilter: ['aria-expanded'] });

		document.querySelector('.lp-menu-panel')?.addEventListener('click', (event) => {
			if (event.target instanceof Element && event.target.closest('a')) collapseMenus();
		});
		matchMedia('(min-width: 72rem)').addEventListener('change', (event) => {
			if (event.matches) collapseMenus();
		});
	}
}

export function initSplashDocking(): void {
	const hero = document.querySelector<HTMLElement>('.lp-hero-field');
	if (!document.querySelector('.header[data-splash]') || !hero) return;
	docEl.dataset.navSplash = '';
	new IntersectionObserver(
		(entries) => {
			const isHeroVisible = entries[0]?.isIntersecting ?? true;
			if (isHeroVisible) delete docEl.dataset.navDocked;
			else docEl.dataset.navDocked = '';
		},
		{ threshold: 0, rootMargin: '-96px 0px 0px 0px' },
	).observe(hero);
}

function attachSlidingIndicator(container: HTMLElement, indicator: HTMLElement, targets: HTMLElement[]): void {
	let activeTarget: HTMLElement | null = null;

	const moveIndicator = (target: HTMLElement, snapImmediately: boolean): void => {
		activeTarget = target;
		const hostBox = container.getBoundingClientRect();
		const itemBox = target.getBoundingClientRect();
		if (snapImmediately) indicator.setAttribute('data-snap', '');
		indicator.style.setProperty(
			'--hl-x',
			`${itemBox.left - hostBox.left - container.clientLeft + container.scrollLeft}px`,
		);
		indicator.style.setProperty(
			'--hl-y',
			`${itemBox.top - hostBox.top - container.clientTop + container.scrollTop}px`,
		);
		indicator.style.setProperty('--hl-w', `${itemBox.width}px`);
		indicator.style.setProperty('--hl-h', `${itemBox.height}px`);
		if (snapImmediately) {
			indicator.getBoundingClientRect();
			indicator.removeAttribute('data-snap');
		}
		indicator.setAttribute('data-on', '');
	};

	const hideIndicator = (): void => {
		activeTarget = null;
		indicator.removeAttribute('data-on');
	};

	for (const target of targets) {
		target.addEventListener('pointerenter', () => moveIndicator(target, !indicator.hasAttribute('data-on')));
		target.addEventListener('focus', () => moveIndicator(target, !indicator.hasAttribute('data-on')));
	}
	container.addEventListener(
		'scroll',
		() => {
			if (activeTarget && indicator.hasAttribute('data-on')) moveIndicator(activeTarget, true);
		},
		{ passive: true },
	);
	container.addEventListener('pointerleave', hideIndicator);
	container.addEventListener('focusout', (event) => {
		if (!(event.relatedTarget instanceof Node) || !container.contains(event.relatedTarget)) {
			hideIndicator();
		}
	});
}

export function initSlidingIndicators(): void {
	for (const panel of document.querySelectorAll<HTMLElement>('.nav-panel')) {
		const hl = panel.querySelector<HTMLElement>('.nav-hl');
		if (hl) attachSlidingIndicator(panel, hl, Array.from(panel.querySelectorAll<HTMLElement>('ul a')));
	}
	const nav = document.querySelector<HTMLElement>('.glass-nav');
	const topHl = nav?.querySelector<HTMLElement>('.nav-top-hl');
	if (nav && topHl) {
		attachSlidingIndicator(
			nav,
			topHl,
			Array.from(nav.querySelectorAll<HTMLElement>(':scope > ul > li > .nav-link')),
		);
	}
}
