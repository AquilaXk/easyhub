---
name: frontend-design
description: Design and build distinctive, production-grade web interfaces and UI components.
when_to_use: Building websites, landing pages, dashboards, or polished HTML/CSS/React UI components.
license: Apache-2.0 (see LICENSE.txt)
---

# Frontend Design

Guide the creation of distinctive, production-grade frontend interfaces that avoid generic, cookie-cutter aesthetics. Deliver real working code with deliberate typographic, color, layout, and motion choices.

## Output Requirements

When creating a standalone static web project, name the entry HTML file `index.html` so it works out of the box with standard hosting and preview tooling. When editing an existing application, follow the repository's existing framework, routing, and design-system structure.

## Design Thinking

Before writing code, establish the product context and commit to a clear aesthetic direction:
- **Purpose**: What problem does this interface solve, and who uses it?
- **Tone**: Choose a cohesive aesthetic suited to the context (for example editorial/magazine, refined minimal, industrial/utilitarian, retro-futuristic, organic/natural, art deco/geometric, soft/pastel, or brutalist/raw) and apply it consistently.
- **Constraints**: Respect framework, responsiveness, performance, and accessibility requirements (semantic HTML, keyboard navigation, contrast ratios).
- **Differentiation**: Identify the one visual or interactive detail that gives the interface a distinct identity.

Bold maximalism and disciplined minimalism both succeed when executed with clarity and intentionality.

Then implement working code (HTML/CSS/JS, React, Vue, or the project's stack) that is:
- Production-grade, responsive, and accessible
- Visually distinctive and cohesive
- Refined in spacing, hierarchy, states, and edge cases

## Frontend Aesthetics Guidelines

Focus on:
- **Typography**: Select characterful, readable typefaces that fit the domain. Pair a distinctive display font with a clean, legible body font rather than falling back to default system or overused generic stacks when custom typography is appropriate.
- **Color & Theme**: Commit to a cohesive palette using CSS custom properties for consistency. Dominant surfaces with sharp, purposeful accents outperform flat, evenly-distributed palettes. Verify WCAG contrast across both light and dark themes when applicable.
- **Motion**: Use targeted animations and micro-interactions that clarify state transitions. Prefer CSS transitions/keyframes for static pages and respect `prefers-reduced-motion`. Focus on high-impact moments (such as orchestrated initial reveals or responsive hover/focus feedback) instead of noisy scattered animations.
- **Spatial Composition**: Use deliberate hierarchy, rhythmic spacing, and purposeful grids. Balance generous negative space or controlled information density according to the user's workflow.
- **Backgrounds & Surface Detail**: Build depth and atmosphere suited to the tone using subtle gradients, borders, textures, layered surfaces, or shadows rather than flat undifferentiated containers.

Avoid generic cookie-cutter aesthetics: cliched purple-on-white gradients, repetitive template hero layouts, and unexamined default component styles that ignore the product domain.

Match implementation complexity to the chosen direction: expressive editorial or showcase sites call for rich visual choreography, while dense dashboards and developer tools call for restraint, crisp alignment, and high legibility.
