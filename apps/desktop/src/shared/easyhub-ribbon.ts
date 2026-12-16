// GENERATED FILE — do not edit by hand: run scripts/generate-ribbon-ts.mjs.
// Geometry and paint stops of the ribbon EH artwork in design/brand/easyhub-ribbon.svg.
// Kept as data so the renderer (JSX) and the computer-use overlay (HTML string)
// draw the same paths and gradients from one owner.
export const EASYHUB_RIBBON_VIEWBOX = '0 0 512 512';
// WHY: The optical highlight strokes end at the path bounds; pad the cropped
// box by 1 unit so their round caps are not clipped.
export const EASYHUB_RIBBON_INK_VIEWBOX = '73 109 366 294';

export type RibbonGradient = {
  id: 'main' | 'mid' | 'left-top' | 'left-bottom' | 'right-top' | 'right-bottom' | 'edge';
  x1: string;
  y1: string;
  x2: string;
  y2: string;
  stops: readonly { offset: string; color: string; opacity?: string }[];
};

export const EASYHUB_RIBBON_GRADIENTS: readonly RibbonGradient[] = [
  {
    id: 'main',
    x1: '74',
    y1: '256',
    x2: '438',
    y2: '256',
    stops: [
      { offset: '0%', color: '#4F46E5' },
      { offset: '28%', color: '#1E7CF5' },
      { offset: '50%', color: '#06C8F4' },
      { offset: '68%', color: '#76D0A0' },
      { offset: '80%', color: '#F6B21D' },
      { offset: '100%', color: '#F95715' },
    ],
  },
  {
    id: 'mid',
    x1: '74',
    y1: '256',
    x2: '270',
    y2: '256',
    stops: [
      { offset: '0%', color: '#4F46E5' },
      { offset: '45%', color: '#1B7FF5' },
      { offset: '100%', color: '#06D6FA' },
    ],
  },
  {
    id: 'left-top',
    x1: '176',
    y1: '160',
    x2: '262',
    y2: '160',
    stops: [
      { offset: '0%', color: '#1E3A9A', opacity: '0' },
      { offset: '55%', color: '#1E3A9A', opacity: '0.38' },
      { offset: '100%', color: '#0C236B', opacity: '0.62' },
    ],
  },
  {
    id: 'left-bottom',
    x1: '176',
    y1: '352',
    x2: '262',
    y2: '352',
    stops: [
      { offset: '0%', color: '#1E3A9A', opacity: '0' },
      { offset: '55%', color: '#1E3A9A', opacity: '0.38' },
      { offset: '100%', color: '#0C236B', opacity: '0.62' },
    ],
  },
  {
    id: 'right-top',
    x1: '340',
    y1: '230',
    x2: '438',
    y2: '120',
    stops: [
      { offset: '0%', color: '#B91C1C', opacity: '0.42' },
      { offset: '60%', color: '#EA580C', opacity: '0.22' },
      { offset: '100%', color: '#FB923C', opacity: '0' },
    ],
  },
  {
    id: 'right-bottom',
    x1: '340',
    y1: '282',
    x2: '438',
    y2: '392',
    stops: [
      { offset: '0%', color: '#B91C1C', opacity: '0.42' },
      { offset: '60%', color: '#EA580C', opacity: '0.22' },
      { offset: '100%', color: '#FB923C', opacity: '0' },
    ],
  },
  {
    id: 'edge',
    x1: '185',
    y1: '110',
    x2: '355',
    y2: '256',
    stops: [
      { offset: '0%', color: '#FFFFFF', opacity: '0' },
      { offset: '48%', color: '#FFFFFF', opacity: '0.3' },
      { offset: '100%', color: '#FFFFFF', opacity: '0' },
    ],
  },
];

export type RibbonPath = {
  d: string;
  fill?: RibbonGradient['id'];
  stroke?: RibbonGradient['id'];
  strokeWidth?: string;
  strokeLinecap?: 'round';
};

export const EASYHUB_RIBBON_PATHS: readonly RibbonPath[] = [
  {
    d: 'M 99 231 L 234 231 C 240 231 244 228 247 224 L 273 256 L 247 288 C 244 284 240 281 234 281 L 99 281 A 25 25 0 0 1 99 231 Z',
    fill: 'mid',
  },
  {
    d: 'M 74 110 L 202 110 C 264 110 294 148 298 198 C 301 223 314 231 340 231 C 374 231 388 214 388 180 L 388 164 C 388 130 409 110 438 110 L 438 402 C 409 402 388 382 388 348 L 388 332 C 388 298 374 281 340 281 C 314 281 301 289 298 314 C 294 364 264 402 202 402 L 74 402 C 74 374 96 352 124 352 L 202 352 C 234 352 252 334 256 304 L 304 256 L 256 208 C 252 178 234 160 202 160 L 124 160 C 96 160 74 138 74 110 Z',
    fill: 'main',
  },
  {
    d: 'M 168 110 C 226 112 258 144 262 196 L 256 208 C 252 178 234 160 202 160 L 168 160 Z',
    fill: 'left-top',
  },
  {
    d: 'M 168 402 C 226 400 258 368 262 316 L 256 304 C 252 334 234 352 202 352 L 168 352 Z',
    fill: 'left-bottom',
  },
  {
    d: 'M 340 231 C 374 231 388 214 388 180 L 388 164 C 388 130 409 110 438 110 L 438 156 C 424 198 394 228 340 231 Z',
    fill: 'right-top',
  },
  {
    d: 'M 340 281 C 374 281 388 298 388 332 L 388 348 C 388 382 409 402 438 402 L 438 356 C 424 314 394 284 340 281 Z',
    fill: 'right-bottom',
  },
  {
    d: 'M 184 110 C 234 112 260 154 274 202 C 284 226 306 231 340 231',
    stroke: 'edge',
    strokeWidth: '2',
    strokeLinecap: 'round',
  },
  {
    d: 'M 184 402 C 234 400 260 358 274 310 C 284 286 306 281 340 281',
    stroke: 'edge',
    strokeWidth: '2',
    strokeLinecap: 'round',
  },
];
