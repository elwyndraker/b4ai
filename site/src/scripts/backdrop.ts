// A quiet, living background: drifting clouds of faint characters on a text grid that
// brighten around the pointer. Runs at a low frame rate, pauses when the tab is hidden,
// and draws one still frame for people who prefer reduced motion.

const CHARS = ' ·.:+*'; // index 0 is never drawn
const FONT_PX = 11;

// Smooth 3D value noise.
function hash(x: number, y: number, z: number) {
	let h = (x * 374761393 + y * 668265263 + z * 2147483647) | 0;
	h = (h ^ (h >>> 13)) * 1274126177;
	return ((h ^ (h >>> 16)) >>> 0) / 4294967296;
}
function noise3(x: number, y: number, z: number) {
	const xi = Math.floor(x),
		yi = Math.floor(y),
		zi = Math.floor(z);
	const xf = x - xi,
		yf = y - yi,
		zf = z - zi;
	const u = xf * xf * (3 - 2 * xf),
		v = yf * yf * (3 - 2 * yf),
		w = zf * zf * (3 - 2 * zf);
	const l = (a: number, b: number, t: number) => a + (b - a) * t;
	const c = (dx: number, dy: number, dz: number) => hash(xi + dx, yi + dy, zi + dz);
	return l(
		l(l(c(0, 0, 0), c(1, 0, 0), u), l(c(0, 1, 0), c(1, 1, 0), u), v),
		l(l(c(0, 0, 1), c(1, 0, 1), u), l(c(0, 1, 1), c(1, 1, 1), u), v),
		w,
	);
}

export function startBackdrop(canvas: HTMLCanvasElement) {
	const ctx = canvas.getContext('2d');
	if (!ctx) return;
	const reduced = matchMedia('(prefers-reduced-motion: reduce)').matches;
	const soft = canvas.dataset.soft !== undefined; // the docs: calmer, for reading
	let w = 0,
		h = 0,
		dpr = 1,
		cw = 7,
		ch = 13,
		cols = 0,
		rows = 0;
	let color = '#9c968a',
		accent = '#b4380b',
		alpha = 0.5;
	let atlas: HTMLCanvasElement[] = [];
	let atlasHot: HTMLCanvasElement[] = [];
	let mx = -1e4,
		my = -1e4;

	function sprite(ch_: string, fill: string) {
		const c = document.createElement('canvas');
		c.width = Math.ceil(cw * dpr);
		c.height = Math.ceil(ch * dpr);
		const g = c.getContext('2d')!;
		g.scale(dpr, dpr);
		g.font = `${FONT_PX}px "Departure Mono", ui-monospace, monospace`;
		g.textAlign = 'center';
		g.textBaseline = 'middle';
		g.fillStyle = fill;
		g.fillText(ch_, cw / 2, ch / 2 + 0.5);
		return c;
	}

	function setup() {
		const s = getComputedStyle(document.documentElement);
		const dark = document.documentElement.dataset.theme === 'dark';
		color = s.getPropertyValue('--faint').trim() || color;
		accent = s.getPropertyValue('--accent').trim() || accent;
		alpha = (dark ? 0.75 : 0.7) * (soft ? 0.85 : 1);
		dpr = 1; // faint dust doesn't need Retina sharpness; a quarter of the pixels
		w = window.innerWidth;
		h = window.innerHeight;
		canvas.width = Math.round(w * dpr);
		canvas.height = Math.round(h * dpr);
		ctx!.font = `${FONT_PX}px "Departure Mono", ui-monospace, monospace`;
		cw = Math.max(5, Math.round(ctx!.measureText('M').width)) + 2;
		ch = Math.round(FONT_PX * 1.2) + 2;
		cols = Math.ceil(w / cw);
		rows = Math.ceil(h / ch);
		prepare();
		atlas = CHARS.split('').map((c) => sprite(c, color));
		atlasHot = CHARS.split('').map((c) => sprite(c, accent));
	}

	// Dust: each cell may hold a dot; slow noise clouds decide how many show, and each dot
	// twinkles. Dots near the pointer light up in the accent colour. To stay cheap, the
	// clouds are computed on a coarse grid (one value per 4 x 4 cells) and blended.
	const G = 4;
	let cell = new Float32Array(0); // per cell: random threshold, glyph kind, twinkle phase
	let coarse = new Float32Array(0);
	let gcols = 0,
		grows = 0;
	function prepare() {
		cell = new Float32Array(cols * rows * 2);
		for (let r = 0; r < rows; r++)
			for (let c = 0; c < cols; c++) {
				const i = (r * cols + c) * 2;
				cell[i] = hash(c, r, 7);
				cell[i + 1] = hash(c, r, 13);
			}
		gcols = Math.ceil(cols / G) + 2;
		grows = Math.ceil(rows / G) + 2;
		coarse = new Float32Array(gcols * grows);
	}

	function draw(t: number) {
		ctx!.setTransform(dpr, 0, 0, dpr, 0, 0);
		ctx!.clearRect(0, 0, w, h);
		const time = reduced ? 0 : t * 0.00005;
		for (let gy = 0; gy < grows; gy++)
			for (let gx = 0; gx < gcols; gx++)
				coarse[gy * gcols + gx] =
					noise3(gx * G * 0.045 + time * 3, gy * G * 0.075, time) * 0.7 + noise3(gx * G * 0.11, gy * G * 0.17 - time * 2, time * 2) * 0.3;
		const tw0 = t * 0.0015;
		for (let r = 0; r < rows; r++) {
			const y = r * ch;
			const gy = r / G,
				y0 = gy | 0,
				fy = gy - y0;
			for (let c = 0; c < cols; c++) {
				const gx = c / G,
					x0 = gx | 0,
					fx = gx - x0;
				const k = y0 * gcols + x0;
				const top = coarse[k] + (coarse[k + 1] - coarse[k]) * fx;
				const bot = coarse[k + gcols] + (coarse[k + gcols + 1] - coarse[k + gcols]) * fx;
				const cloud = top + (bot - top) * fy;
				const x = c * cw;
				const dx = x - mx,
					dy = y - my;
				const d2 = dx * dx + dy * dy;
				const near = d2 < 22500 ? 1 - Math.sqrt(d2) / 150 : 0;
				const density = Math.max(0, (cloud - 0.38) * 0.9) + near * near * 0.45 + 0.045;
				const i = (r * cols + c) * 2;
				const rnd = cell[i];
				if (rnd > density) continue;
				const kind = cell[i + 1];
				const gi = cloud > 0.62 && kind > 0.9 ? (kind > 0.985 ? 5 : 4) : kind > 0.55 ? 2 : 1;
				const tw = 0.55 + 0.45 * Math.sin(tw0 + rnd * 60);
				ctx!.globalAlpha = Math.min(1, alpha * tw * (0.45 + cloud * 0.9 + near * 0.8));
				ctx!.drawImage(near > 0.35 ? atlasHot[gi] : atlas[gi], x, y, cw, ch);
			}
		}
		ctx!.globalAlpha = 1;
	}

	let raf = 0,
		lastDraw = 0;
	function loop(t: number) {
		if (t - lastDraw > 100) {
			// ten frames a second is plenty for slow dust
			lastDraw = t;
			draw(t);
		}
		raf = requestAnimationFrame(loop);
	}

	setup();
	draw(performance.now());
	document.fonts?.ready.then(() => {
		setup();
		draw(performance.now());
	});
	window.addEventListener('resize', () => {
		setup();
		draw(performance.now());
	});
	new MutationObserver(() => {
		setup();
		draw(performance.now());
	}).observe(document.documentElement, { attributes: true, attributeFilter: ['data-theme'] });
	if (reduced) return;
	window.addEventListener(
		'pointermove',
		(e) => {
			mx = e.clientX;
			my = e.clientY;
		},
		{ passive: true },
	);
	document.addEventListener('visibilitychange', () => {
		cancelAnimationFrame(raf);
		if (!document.hidden) raf = requestAnimationFrame(loop);
	});
	raf = requestAnimationFrame(loop);
}
