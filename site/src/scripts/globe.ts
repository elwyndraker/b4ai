// The home page hero: an ASCII globe drawn on a character grid, like a text-mode game.
// Land is shaded with characters, oceans are fine Braille dots, the rim glows, and a
// holographic core sits inside. As the page scrolls, the shell bursts into shards that
// fly outward in 3D; seven of them carry the feature labels, tied back to the logo.
//
// Markup it expects (see src/pages/index.astro):
//   <section data-globe>                   tall section that drives the scroll effect
//     <div class="hero-sticky">
//       <canvas></canvas>
//       <div class="hero-copy">…</div>     the globe starts below this
//       <li data-piece-label="0..6">…</li>
//
// With prefers-reduced-motion it draws one still frame and never animates.

import { LAND_B64, LAND_H, LAND_W } from './land';

const RAMP = ' .:-=+*cosaxwOQ#%@'; // dark → bright; index 0 is never drawn
const TILES = 150; // shards the shell breaks into
const TAU = Math.PI * 2;
const DEG = Math.PI / 180;
const CORE_R = 0.36;

const OCEAN = 0,
	LAND = 1,
	GRID = 2,
	CORE = 3;
// Colour slots
const INK = 0,
	TEXT = 1,
	MUTED = 2,
	FAINT = 3,
	GLOW = 4,
	GLOW_DIM = 5;

// Braille dot bits for a 2 x 4 cell, indexed [row][col].
const BRAILLE = [
	[0x01, 0x08],
	[0x02, 0x10],
	[0x04, 0x20],
	[0x40, 0x80],
];

const clamp = (v: number, a: number, b: number) => Math.min(b, Math.max(a, v));
const smooth = (a: number, b: number, v: number) => {
	const t = clamp((v - a) / (b - a), 0, 1);
	return t * t * (3 - 2 * t);
};
const lerp = (a: number, b: number, t: number) => a + (b - a) * t;

// Seeded random numbers, so the shards are the same on every visit.
function rng(seed: number) {
	return () => {
		seed = (seed * 1664525 + 1013904223) >>> 0;
		return seed / 4294967296;
	};
}

function landMask() {
	const raw = atob(LAND_B64);
	const bytes = new Uint8Array(raw.length);
	for (let i = 0; i < raw.length; i++) bytes[i] = raw.charCodeAt(i);
	return (lat: number, lon: number) => {
		const x = (((Math.floor(((lon + 180) / 360) * LAND_W) % LAND_W) + LAND_W) % LAND_W);
		const y = clamp(Math.floor(((90 - lat) / 180) * LAND_H), 0, LAND_H - 1);
		const i = y * LAND_W + x;
		return (bytes[i >> 3] & (1 << (i & 7))) !== 0;
	};
}

// Rx(ax) * Ry(ay), row-major 3 x 3.
function rotXY(ax: number, ay: number) {
	const cx = Math.cos(ax),
		sx = Math.sin(ax),
		cy = Math.cos(ay),
		sy = Math.sin(ay);
	return [cy, 0, sy, sx * sy, cx, -sx * cy, -cx * sy, sx, cx * cy];
}
function axisAngle(out: Float32Array, o: number, x: number, y: number, z: number, a: number) {
	const c = Math.cos(a),
		s = Math.sin(a),
		t = 1 - c;
	out[o] = t * x * x + c;
	out[o + 1] = t * x * y - s * z;
	out[o + 2] = t * x * z + s * y;
	out[o + 3] = t * x * y + s * z;
	out[o + 4] = t * y * y + c;
	out[o + 5] = t * y * z - s * x;
	out[o + 6] = t * x * z - s * y;
	out[o + 7] = t * y * z + s * x;
	out[o + 8] = t * z * z + c;
}

export function startGlobe(root: HTMLElement) {
	const canvasEl = root.querySelector('canvas');
	const context = canvasEl?.getContext('2d');
	if (!canvasEl || !context) return;
	const canvas: HTMLCanvasElement = canvasEl;
	const ctx: CanvasRenderingContext2D = context;
	const labels = Array.from(root.querySelectorAll<HTMLElement>('[data-piece-label]'));
	const copy = root.querySelector<HTMLElement>('.hero-copy');
	const K = labels.length;
	const reduced = matchMedia('(prefers-reduced-motion: reduce)').matches;
	const isLand = landMask();

	// ---- Shards ------------------------------------------------------------------
	const rand = rng(7);
	const seeds = new Float32Array(TILES * 3);
	const tileDist = new Float32Array(TILES);
	const tileAxis = new Float32Array(TILES * 3);
	const tileSpin = new Float32Array(TILES);
	{
		const golden = Math.PI * (3 - Math.sqrt(5));
		for (let i = 0; i < TILES; i++) {
			// Jittered Fibonacci points: even coverage, irregular shard shapes.
			const y = clamp(1 - (2 * (i + 0.5)) / TILES + (rand() - 0.5) * 0.04, -1, 1);
			const r = Math.sqrt(1 - y * y);
			const phi = i * golden + (rand() - 0.5) * 0.5;
			seeds.set([Math.cos(phi) * r, y, Math.sin(phi) * r], i * 3);
			tileDist[i] = 0.35 + rand() * 1.1;
			const ax = rand() - 0.5,
				ay = rand() - 0.5,
				az = rand() - 0.5;
			const l = Math.hypot(ax, ay, az) || 1;
			tileAxis.set([ax / l, ay / l, az / l], i * 3);
			tileSpin[i] = (rand() - 0.5) * 2.4;
		}
	}
	function nearestTile(x: number, y: number, z: number) {
		let best = 0,
			bd = -2;
		for (let t = 0; t < TILES; t++) {
			const d = x * seeds[t * 3] + y * seeds[t * 3 + 1] + z * seeds[t * 3 + 2];
			if (d > bd) {
				bd = d;
				best = t;
			}
		}
		return best;
	}

	// ---- Points: the shell, its grid lines, and the inner core ---------------------
	let n = 0;
	let P = new Float32Array(0); // x, y, z (y up, z towards the viewer)
	let type = new Uint8Array(0);
	let tile = new Uint16Array(0);
	let noise = new Float32Array(0);
	// Per point, this frame:
	let sx = new Float32Array(0),
		sy = new Float32Array(0),
		sz = new Float32Array(0),
		sb = new Float32Array(0),
		sf = new Uint8Array(0),
		sc = new Int32Array(0);

	function build(surface: number) {
		const pts: number[] = [];
		const add = (x: number, y: number, z: number, ty: number) => pts.push(x, y, z, ty);
		const golden = Math.PI * (3 - Math.sqrt(5));
		for (let i = 0; i < surface; i++) {
			const y = 1 - (2 * (i + 0.5)) / surface;
			const r = Math.sqrt(1 - y * y);
			const phi = i * golden;
			const x = Math.cos(phi) * r,
				z = Math.sin(phi) * r;
			add(x, y, z, isLand(Math.asin(y) / DEG, Math.atan2(z, x) / DEG) ? LAND : OCEAN);
		}
		const sphere = (lat: number, lon: number, rad: number, ty: number) =>
			add(Math.cos(lat) * Math.cos(lon) * rad, Math.sin(lat) * rad, Math.cos(lat) * Math.sin(lon) * rad, ty);
		for (let m = 0; m < 12; m++) for (let i = 0; i < 140; i++) sphere((-80 + (160 * i) / 139) * DEG, m * 30 * DEG, 1.004, GRID);
		for (const lat of [-60, -30, 0, 30, 60]) for (let i = 0; i < 280; i++) sphere(lat * DEG, (i / 280) * TAU, 1.004, GRID);
		for (let m = 0; m < 18; m++) for (let i = 0; i < 70; i++) sphere((-85 + (170 * i) / 69) * DEG, m * 20 * DEG, CORE_R, CORE);
		for (let lat = -60; lat <= 60; lat += 20) for (let i = 0; i < 130; i++) sphere(lat * DEG, (i / 130) * TAU, CORE_R, CORE);

		n = pts.length / 4;
		P = new Float32Array(n * 3);
		type = new Uint8Array(n);
		tile = new Uint16Array(n);
		noise = new Float32Array(n);
		const nr = rng(11);
		for (let i = 0; i < n; i++) {
			const x = pts[i * 4],
				y = pts[i * 4 + 1],
				z = pts[i * 4 + 2];
			P[i * 3] = x;
			P[i * 3 + 1] = y;
			P[i * 3 + 2] = z;
			type[i] = pts[i * 4 + 3];
			tile[i] = type[i] === CORE ? 0 : nearestTile(x, y, z);
			noise[i] = nr();
		}
		sx = new Float32Array(n);
		sy = new Float32Array(n);
		sz = new Float32Array(n);
		sb = new Float32Array(n);
		sf = new Uint8Array(n);
		sc = new Int32Array(n);
	}

	// ---- Character grid ---------------------------------------------------------
	const FONT_PX = 11; // Departure Mono is drawn on an 11px pixel grid
	const FONT = `${FONT_PX}px "Departure Mono", "DejaVu Sans Mono", ui-monospace, monospace`;
	let cw = 7,
		ch = 13,
		cols = 0,
		rows = 0;
	let zbuf = new Float32Array(0),
		znoise = new Float32Array(0),
		landN = new Uint16Array(0),
		landB = new Float32Array(0),
		oceanN = new Uint16Array(0),
		oceanB = new Float32Array(0),
		bits = new Uint8Array(0),
		gridBits = new Uint8Array(0),
		coreBits = new Uint8Array(0),
		cflags = new Uint8Array(0),
		marks = new Uint32Array(0);
	let markFrame = 1;
	const touched: number[] = [];

	let w = 0,
		h = 0,
		dpr = 1,
		copyBottom = 0;
	let palette = ['#1b1a17', '#2b2924', '#5f5a50', '#9c968a', '#b4380b', '#b4380b'];
	let dark = false;
	// Every character is drawn once per colour into one sprite sheet, then copied from it:
	// much faster than drawing text, or copying from thousands of separate canvases.
	const PAD = 5;
	const slots = new Map<number, number>();
	let sheet = document.createElement('canvas');
	let sheetCtx = sheet.getContext('2d')!;
	let slotW = 1,
		slotH = 1,
		perRow = 1;
	function resetSheet() {
		slots.clear();
		slotW = Math.ceil((cw + PAD * 2) * dpr);
		slotH = Math.ceil((ch + PAD * 2) * dpr);
		perRow = Math.floor(2048 / slotW);
		sheet = document.createElement('canvas');
		sheet.width = perRow * slotW;
		sheet.height = Math.ceil(1700 / perRow) * slotH; // room for 6 colours x 280 characters
		sheetCtx = sheet.getContext('2d')!;
	}

	function readColors() {
		const s = getComputedStyle(document.documentElement);
		const v = (name: string, fb: string) => s.getPropertyValue(name).trim() || fb;
		dark = document.documentElement.dataset.theme === 'dark';
		const accent = v('--accent', palette[4]);
		palette = [v('--ink', palette[0]), v('--text', palette[1]), v('--muted', palette[2]), v('--faint', palette[3]), accent, accent];
		resetSheet();
	}

	function slot(color: number, code: number) {
		const key = color * 70000 + code;
		let i = slots.get(key);
		if (i !== undefined) return i;
		i = slots.size;
		slots.set(key, i);
		const g = sheetCtx;
		const x = (i % perRow) * slotW,
			y = Math.floor(i / perRow) * slotH;
		g.save();
		g.setTransform(dpr, 0, 0, dpr, x, y);
		g.font = FONT;
		g.textAlign = 'center';
		g.textBaseline = 'middle';
		g.fillStyle = palette[color];
		if (color === GLOW_DIM) g.globalAlpha = dark ? 0.6 : 0.5;
		if (color === GLOW) {
			g.shadowColor = palette[color];
			g.shadowBlur = (dark ? 7 : 3) * dpr;
		}
		g.fillText(String.fromCharCode(code), PAD + cw / 2, PAD + ch / 2 + 0.5);
		g.restore();
		return i;
	}

	function resize() {
		const r = canvas.getBoundingClientRect();
		// Drawn at the pixel font's own size, then scaled up with hard pixel edges
		// (image-rendering: pixelated): crisp, and a quarter of the pixels on Retina screens.
		dpr = 1;
		w = r.width;
		h = r.height;
		canvas.width = Math.round(w * dpr);
		canvas.height = Math.round(h * dpr);
		ctx.font = FONT;
		cw = Math.max(5, Math.round(ctx.measureText('M').width));
		ch = Math.round(FONT_PX * 1.2);
		cols = Math.ceil(w / cw);
		rows = Math.ceil(h / ch);
		const cells = cols * rows;
		zbuf = new Float32Array(cells);
		znoise = new Float32Array(cells);
		landN = new Uint16Array(cells);
		landB = new Float32Array(cells);
		oceanN = new Uint16Array(cells);
		oceanB = new Float32Array(cells);
		bits = new Uint8Array(cells);
		gridBits = new Uint8Array(cells);
		coreBits = new Uint8Array(cells);
		cflags = new Uint8Array(cells);
		marks = new Uint32Array(cells);
		touched.length = 0;
		const want = w < 700 ? 9000 : 15000;
		if (n === 0 || Math.abs(n - want) > 5000) build(want);
		copyBottom = copy ? copy.getBoundingClientRect().bottom - r.top : h * 0.35;
		resetSheet();
	}

	function progress() {
		if (reduced) return 0;
		const r = root.getBoundingClientRect();
		const total = r.height - window.innerHeight;
		return total > 0 ? clamp(-r.top / total, 0, 1) : 0;
	}

	// ---- The shards that carry the labels -----------------------------------------
	const labelTile = new Int32Array(Math.max(K, 1)).fill(-1);
	const tileLabel = new Int8Array(TILES).fill(-1);
	const theta = Array.from({ length: K }, (_, k) => -Math.PI / 2 + (k * TAU) / K);
	let locked = false;

	// When the burst starts, pick one shard facing each label's direction.
	function lockLabels(G: number[]) {
		const used = new Set<number>();
		for (let k = 0; k < K; k++) {
			const tx = Math.cos(theta[k]),
				ty = Math.sin(theta[k]);
			let best = -1,
				score = -9;
			for (let t = 0; t < TILES; t++) {
				if (used.has(t)) continue;
				const x = seeds[t * 3],
					y = seeds[t * 3 + 1],
					z = seeds[t * 3 + 2];
				const px = G[0] * x + G[1] * y + G[2] * z;
				const py = -(G[3] * x + G[4] * y + G[5] * z);
				const pz = G[6] * x + G[7] * y + G[8] * z;
				if (pz < 0.15) continue;
				const s = (px * tx + py * ty) / (Math.hypot(px, py) || 1) + pz * 0.3;
				if (s > score) {
					score = s;
					best = t;
				}
			}
			labelTile[k] = best;
			if (best >= 0) used.add(best);
		}
		locked = true;
	}

	// ---- Frame ------------------------------------------------------------------
	const tileC = new Float32Array(TILES * 3);
	const tileO = new Float32Array(TILES * 3);
	const tileM = new Float32Array(TILES * 9);
	const norm = (x: number, y: number, z: number) => {
		const l = Math.hypot(x, y, z);
		return [x / l, y / l, z / l];
	};
	const L = norm(-0.45, 0.6, 0.75); // light from the upper left, in front
	const Hv = norm(L[0], L[1], L[2] + 1); // halfway to the viewer, for glints
	const DC = 3.6; // camera distance, in globe radii
	const labelPos = new Float32Array(Math.max(K, 1) * 2);

	const vars = new Map<string, number>();
	function setVar(name: string, v: number) {
		const r = Math.round(v * 200) / 200;
		if (vars.get(name) === r) return;
		vars.set(name, r);
		root.style.setProperty(name, String(r));
	}

	let angle = -1.25; // start with Africa and Europe facing the viewer
	let last = performance.now();

	function frame(now: number) {
		const dt = Math.min(now - last, 100);
		last = now;
		markFrame++;
		const p = progress();
		const e = 1 - Math.pow(1 - smooth(0.1, 0.62, p), 3); // fast burst, slow settle

		setVar('--copy', 1 - smooth(0.02, 0.15, p));
		setVar('--hub', smooth(0.3, 0.6, p));
		setVar('--labels', smooth(0.55, 0.8, p));

		if (!reduced) angle += dt * 0.00011 * (1 - 0.7 * e);

		// Start: the globe fills the space under the headline. End: shards fill the screen.
		const room = h - 60 - copyBottom;
		const R0 = Math.max(Math.min(w * (w < 700 ? 0.44 : 0.3), room / 2 - 6), Math.min(w * 0.3, 120));
		const R1 = Math.min(w * 0.2, h * 0.2);
		const R = lerp(R0, R1, e);
		const cx = w / 2;
		const cy = lerp(copyBottom + 26 + R0, h * 0.5, e);
		const ringX = clamp(w / 2 - 350, R1 * 1.3, R1 * 2.6) / R;
		const ringY = Math.min(h * 0.3, R1 * 1.9) / R;

		const G = rotXY(0.36, angle);
		const Gc = rotXY(0.36, -angle * 1.8); // the core turns the other way

		if (e <= 0) locked = false;
		else if (!locked && K) lockLabels(G);
		tileLabel.fill(-1);
		if (locked) for (let k = 0; k < K; k++) if (labelTile[k] >= 0) tileLabel[labelTile[k]] = k;

		// Each shard flies outward along its own direction, spinning; labelled shards
		// fly to their label's place on a ring around the logo.
		for (let t = 0; t < TILES; t++) {
			const x = seeds[t * 3],
				y = seeds[t * 3 + 1],
				z = seeds[t * 3 + 2];
			const c0 = G[0] * x + G[1] * y + G[2] * z;
			const c1 = G[3] * x + G[4] * y + G[5] * z;
			const c2 = G[6] * x + G[7] * y + G[8] * z;
			tileC[t * 3] = c0;
			tileC[t * 3 + 1] = c1;
			tileC[t * 3 + 2] = c2;
			const k = tileLabel[t];
			if (k >= 0) {
				tileO[t * 3] = (Math.cos(theta[k]) * ringX - c0) * e;
				tileO[t * 3 + 1] = (-Math.sin(theta[k]) * ringY - c1) * e;
				tileO[t * 3 + 2] = (0.25 - c2) * e;
				axisAngle(tileM, t * 9, tileAxis[t * 3], tileAxis[t * 3 + 1], tileAxis[t * 3 + 2], tileSpin[t] * 0.25 * e);
			} else {
				const d = tileDist[t] * e * 1.35;
				tileO[t * 3] = c0 * d;
				tileO[t * 3 + 1] = c1 * d;
				tileO[t * 3 + 2] = c2 * d * 0.8;
				axisAngle(tileM, t * 9, tileAxis[t * 3], tileAxis[t * 3 + 1], tileAxis[t * 3 + 2], tileSpin[t] * e);
			}
		}

		// 1. Move and project every point; keep the nearest depth in each cell.
		touched.length = 0;
		const twinkle = now * 0.002;
		for (let i = 0; i < n; i++) {
			const x = P[i * 3],
				y = P[i * 3 + 1],
				z = P[i * 3 + 2];
			const ty = type[i];
			let qx: number, qy: number, qz: number, nx: number, ny: number, nz: number;
			if (ty === CORE) {
				qx = Gc[0] * x + Gc[1] * y + Gc[2] * z;
				qy = Gc[3] * x + Gc[4] * y + Gc[5] * z;
				qz = Gc[6] * x + Gc[7] * y + Gc[8] * z;
				nx = qx / CORE_R;
				ny = qy / CORE_R;
				nz = qz / CORE_R;
			} else {
				const gx = G[0] * x + G[1] * y + G[2] * z;
				const gy = G[3] * x + G[4] * y + G[5] * z;
				const gz = G[6] * x + G[7] * y + G[8] * z;
				const m = tile[i] * 9,
					o = tile[i] * 3;
				const rx = gx - tileC[o],
					ry = gy - tileC[o + 1],
					rz = gz - tileC[o + 2];
				qx = tileC[o] + tileM[m] * rx + tileM[m + 1] * ry + tileM[m + 2] * rz + tileO[o];
				qy = tileC[o + 1] + tileM[m + 3] * rx + tileM[m + 4] * ry + tileM[m + 5] * rz + tileO[o + 1];
				qz = tileC[o + 2] + tileM[m + 6] * rx + tileM[m + 7] * ry + tileM[m + 8] * rz + tileO[o + 2];
				nx = tileM[m] * gx + tileM[m + 1] * gy + tileM[m + 2] * gz;
				ny = tileM[m + 3] * gx + tileM[m + 4] * gy + tileM[m + 5] * gz;
				nz = tileM[m + 6] * gx + tileM[m + 7] * gy + tileM[m + 8] * gz;
			}
			sc[i] = -1;
			const depth = DC - qz;
			if (depth < 0.6) continue;
			const k = DC / depth;
			const px = cx + qx * R * k,
				py = cy - qy * R * k;
			const col = Math.floor(px / cw),
				row = Math.floor(py / ch);
			if (col < 0 || row < 0 || col >= cols || row >= rows) continue;
			const cell = row * cols + col;
			sc[i] = cell;
			sx[i] = px;
			sy[i] = py;
			sz[i] = qz;

			// Light: soft diffuse, a glowing rim, glints on land.
			const d = nx * L[0] + ny * L[1] + nz * L[2];
			let b = (ty === LAND ? 0.3 : 0.12) + (ty === LAND ? 0.7 : 0.88) * Math.max(0, d);
			let f = 0;
			if (nz < 0) b *= 0.35; // the inside of a shard
			else if (nz < 0.12) f |= 1; // rim
			if (ty === LAND) {
				if (nx * Hv[0] + ny * Hv[1] + nz * Hv[2] > 0.965) f |= 2;
				if (noise[i] > 0.992 && Math.sin(twinkle + noise[i] * 400) > 0.6) f |= 2;
			}
			if (ty !== CORE && e > 0.25 && tileLabel[tile[i]] >= 0) f |= 4;
			sb[i] = b;
			sf[i] = f;

			if (marks[cell] !== markFrame) {
				marks[cell] = markFrame;
				zbuf[cell] = qz;
				znoise[cell] = noise[i];
				touched.push(cell);
			} else if (qz > zbuf[cell]) {
				zbuf[cell] = qz;
				znoise[cell] = noise[i];
			}
		}

		// 2. Keep only the front layer of each cell, and gather what it shows.
		const eps = 0.07;
		for (let i = 0; i < n; i++) {
			const cell = sc[i];
			if (cell < 0 || sz[i] < zbuf[cell] - eps) continue;
			const ty = type[i];
			const fx = (sx[i] - (cell % cols) * cw) / cw;
			const fy = (sy[i] - Math.floor(cell / cols) * ch) / ch;
			const bit = BRAILLE[clamp(Math.floor(fy * 4), 0, 3)][fx < 0.5 ? 0 : 1];
			cflags[cell] |= sf[i];
			if (ty === LAND) {
				landN[cell]++;
				landB[cell] += sb[i];
			} else if (ty === OCEAN) {
				oceanN[cell]++;
				if (sb[i] > oceanB[cell]) oceanB[cell] = sb[i];
				bits[cell] |= bit;
			} else if (ty === GRID) gridBits[cell] |= bit;
			else coreBits[cell] |= bit;
		}

		// 3. Draw.
		ctx.setTransform(dpr, 0, 0, dpr, 0, 0);
		ctx.clearRect(0, 0, w, h);

		// Dotted lines from the logo out to the labelled shards.
		if (locked && e > 0.05) {
			ctx.globalAlpha = smooth(0.2, 0.7, e);
			ctx.fillStyle = palette[FAINT];
			const step = 9;
			const offset = reduced ? 0 : (now * 0.015) % step;
			for (let k = 0; k < K; k++) {
				const t = labelTile[k];
				if (t < 0) continue;
				const qx = tileC[t * 3] + tileO[t * 3],
					qy = tileC[t * 3 + 1] + tileO[t * 3 + 1],
					qz = tileC[t * 3 + 2] + tileO[t * 3 + 2];
				const kk = DC / (DC - qz);
				const tx = qx * R * kk,
					ty = -qy * R * kk;
				labelPos[k * 2] = cx + tx;
				labelPos[k * 2 + 1] = cy + ty;
				const len = Math.hypot(tx, ty) || 1;
				for (let dd = len - R * 0.3 - offset; dd > 52; dd -= step) {
					ctx.fillRect(cx + (tx / len) * dd - 1, cy + (ty / len) * dd - 1, 2, 2);
				}
			}
			ctx.globalAlpha = 1;
		}


		for (const cell of touched) {
			const f = cflags[cell];
			const ln = landN[cell];
			let color = -1,
				code = 0;
			if (ln > 0 && ln >= oceanN[cell] * 0.6) {
				const b = landB[cell] / ln;
				const idx = clamp(Math.round(b * (RAMP.length - 1) + (znoise[cell] - 0.5) * 2.4), 1, RAMP.length - 1);
				code = RAMP.charCodeAt(idx);
				color = f & 6 ? GLOW : f & 1 ? GLOW_DIM : b > 0.62 ? INK : b > 0.38 ? TEXT : MUTED;
			} else if (bits[cell] | gridBits[cell]) {
				code = 0x2800 + (bits[cell] | gridBits[cell]);
				color = f & 4 ? GLOW : gridBits[cell] || f & 1 ? GLOW_DIM : oceanB[cell] > 0.65 ? MUTED : FAINT;
			} else if (coreBits[cell]) {
				code = 0x2800 + coreBits[cell];
				color = GLOW;
			}
			if (color >= 0) {
				// Copy 1:1 from the sheet; only glowing characters need their margin.
				const si = slot(color, code);
				const sxp = (si % perRow) * slotW,
					syp = Math.floor(si / perRow) * slotH;
				const dx = (cell % cols) * cw,
					dy = Math.floor(cell / cols) * ch;
				if (color === GLOW) ctx.drawImage(sheet, sxp, syp, slotW, slotH, dx - PAD, dy - PAD, slotW, slotH);
				else ctx.drawImage(sheet, sxp + PAD, syp + PAD, cw, ch, dx, dy, cw, ch);
			}
			landN[cell] = 0;
			landB[cell] = 0;
			oceanN[cell] = 0;
			oceanB[cell] = 0;
			bits[cell] = 0;
			gridBits[cell] = 0;
			coreBits[cell] = 0;
			cflags[cell] = 0;
		}

		// Labels sit just outside their shard.
		if (locked && e > 0.4) {
			for (let k = 0; k < K; k++) {
				const dx = Math.cos(theta[k]),
					dy = Math.sin(theta[k]);
				const el = labels[k];
				let lx = labelPos[k * 2] + dx * R * 0.3;
				let ly = labelPos[k * 2 + 1] + dy * R * 0.3;
				// Keep every label fully on screen.
				const lw = el.offsetWidth,
					lh = el.offsetHeight;
				if (dx < -0.3) lx = Math.max(lx, lw + 12);
				else if (dx > 0.3) lx = Math.min(lx, w - lw - 12);
				else lx = clamp(lx, lw / 2 + 12, w - lw / 2 - 12);
				if (dy < -0.3) ly = Math.max(ly, lh + 8);
				else if (dy > 0.3) ly = Math.min(ly, h - lh - 8);
				const ax = dx > 0.3 ? '0%' : dx < -0.3 ? '-100%' : '-50%';
				const ay = dy > 0.3 ? '0%' : dy < -0.3 ? '-100%' : '-50%';
				const tf = `translate(${lx.toFixed(0)}px, ${ly.toFixed(0)}px) translate(${ax}, ${ay})`;
				if (el.style.transform !== tf) el.style.transform = tf;
				el.style.textAlign = dx > 0.3 ? 'left' : dx < -0.3 ? 'right' : 'center';
			}
		}
	}

	let running = false;
	let raf = 0;
	// Frame budget: on a slow machine, draw every other display frame instead of dropping
	// frames unevenly. Measured continuously, so it adapts both ways.
	// At rest the globe turns so slowly that its characters only change every few frames,
	// so it is redrawn about 15 times a second; while the page scrolls, every frame.
	let cost = 8,
		skip = false,
		lastP = -1,
		lastDraw = 0;
	function loop(now: number) {
		if (running) raf = requestAnimationFrame(loop);
		const p = progress();
		const moving = Math.abs(p - lastP) > 1e-4;
		if (!moving && now - lastDraw < 66) return;
		if (moving && cost > 11 && (skip = !skip)) return;
		lastP = p;
		lastDraw = now;
		const t0 = performance.now();
		frame(now);
		cost = cost * 0.9 + (performance.now() - t0) * 0.1;
	}
	function start() {
		if (running || reduced) return;
		running = true;
		last = performance.now();
		raf = requestAnimationFrame(loop);
	}
	function stop() {
		running = false;
		cancelAnimationFrame(raf);
	}
	const still = () => frame(performance.now());

	readColors();
	resize();
	still();
	document.fonts?.ready.then(() => {
		resize();
		still();
	});
	window.addEventListener('resize', () => {
		resize();
		still();
	});
	new MutationObserver(() => {
		readColors();
		still();
	}).observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
	new IntersectionObserver((entries) => {
		for (const en of entries) en.isIntersecting ? start() : stop();
	}).observe(root);
}
