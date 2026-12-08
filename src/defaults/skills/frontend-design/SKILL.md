---
name: frontend-design
description: Design and implement distinctive, production-ready web interfaces and UI components.
when_to_use: Building or redesigning websites, landing pages, dashboards, or React/HTML UI.
license: Apache-2.0
---

# Frontend Design

Build web interfaces with deliberate visual direction, accessible markup, and clean working code rather than generic template styling.

## Project Alignment

- For standalone static sites, place the entry document at `index.html` so standard preview servers and static hosts serve it immediately.
- Inside an existing codebase, preserve its framework, routing, token system, and build conventions.

## Visual Direction

Decide the visual grammar before writing markup or CSS:
1. **User goal**: Anchor layout density and navigation to the primary task (showcase, documentation, workflow dashboard, or form).
2. **Aesthetic voice**: Pick one coherent direction (editorial, crisp utilitarian, high-contrast minimal, warm tactile, technical console) and carry it through typography, borders, spacing, and states.
3. **Focal signature**: Define one memorable visual or interactive element (hero composition, live data surface, typographic rhythm, or micro-interaction) instead of adding scattered decoration.
4. **Accessibility and performance**: Use semantic landmarks, visible focus rings, keyboard operability, responsive breakpoints, and WCAG-compliant contrast in every supported theme.

## Craft Checklist

- **Type hierarchy**: Pair an intentional display voice with highly legible body and monospace faces; control measure, line height, and scale steps cleanly.
- **Color architecture**: Define semantic CSS custom properties (`surface`, `ink`, `muted`, `border`, `accent`). Rely on disciplined neutral hierarchy with targeted accent usage rather than washed-out multi-hue gradients.
- **Layout rhythm**: Use deliberate grids, consistent spacing increments, and clear visual grouping. Dense operational tools favor sharp alignment and scannability; showcase pages favor breathing room and contrast.
- **Surface depth**: Establish layering through hairline borders, tonal surface steps, and restrained shadows rather than uniform boxed cards.
- **Purposeful motion**: Reserve CSS transitions and keyframes for meaningful state changes and initial choreography, honoring `prefers-reduced-motion`.
