import { createServer } from 'node:http';

import { expect, test, vi } from 'vitest';

import { ChromeDevtools } from './chrome-devtools.ts';
import { createTerminalCore, gridLines, replayTerminal, snapshotGrid } from './terminal-grid.ts';
import { renderOriginal, resolveOriginalInitialDimensions } from './terminal-original.ts';

vi.mock('node:http', () => ({ createServer: vi.fn() }));
vi.mock('./chrome-devtools.ts', () => ({ ChromeDevtools: vi.fn() }));

const viewport = { columns: 40, rows: 24 };
const start = { initialColumns: 76, initialRows: 30 };
const resizes = [{ ...viewport, byteOffset: 0 }];
const requiredPair =
	'renderOriginal requires explicit initialColumns and initialRows when resizes is non-empty';

test.each([{}, { initialColumns: 76 }, { initialRows: 30 }])(
	'incomplete resize origin %o rejects before opening the asset server or Chrome',
	async (partial) => {
		await expect(
			renderOriginal({
				...viewport,
				...partial,
				resizes,
				chrome: '/unused',
				output: '/unused',
				bytes: Buffer.alloc(0),
				checkpoint: 'invalid-origin',
				sourceHead: 'a'.repeat(40),
				binarySha256: 'b'.repeat(64),
			}),
		).rejects.toThrow(requiredPair);
		expect(createServer).not.toHaveBeenCalled();
		expect(ChromeDevtools).not.toHaveBeenCalled();
	},
);

test.each([-1, 0, 1.5, 65536, Number.NaN, Number.POSITIVE_INFINITY])(
	'rejects %s on either axis of the final or initial viewport',
	(invalid) => {
		for (const field of ['columns', 'rows']) {
			expect(() => resolveOriginalInitialDimensions({ ...viewport, [field]: invalid })).toThrow(
				'columns and rows',
			);
		}
		for (const field of ['initialColumns', 'initialRows']) {
			expect(() =>
				resolveOriginalInitialDimensions({ ...viewport, ...start, resizes, [field]: invalid }),
			).toThrow(requiredPair);
		}
	},
);

test('without a resize, only an omitted or identical origin is valid', () => {
	const matching = { initialColumns: 40, initialRows: 24 };
	expect(resolveOriginalInitialDimensions(viewport)).toEqual(matching);
	expect(resolveOriginalInitialDimensions({ ...viewport, ...matching, resizes: [] })).toEqual(
		matching,
	);
	for (const origin of [
		{ initialColumns: 40 },
		{ initialRows: 24 },
		{ ...matching, initialColumns: 41 },
		{ ...matching, initialRows: 25 },
	]) {
		expect(() => resolveOriginalInitialDimensions({ ...viewport, ...origin, resizes: [] })).toThrow(
			'must match',
		);
	}
});

test('accepts inclusive terminal dimension limits without allocating a grid', () => {
	const limits = { initialColumns: 65535, initialRows: 1 };
	expect(
		resolveOriginalInitialDimensions({
			columns: 1,
			rows: 65535,
			...limits,
			resizes: [{ columns: 1, rows: 65535, byteOffset: 0 }],
		}),
	).toEqual(limits);
});

test('76x30 to 40x24 replay preserves the live right margin and every grid byte', async () => {
	// Absolute column 999 clamps to the original right edge before the line reflows.
	const before = Buffer.from('before 📂\x1b[999G!');
	const after = Buffer.from('\r\nafter 界');
	const history = [{ ...viewport, byteOffset: before.length }];
	const { initialColumns, initialRows } = resolveOriginalInitialDimensions({
		...viewport,
		...start,
		resizes: history,
	});
	expect({ initialColumns, initialRows }).toEqual(start);
	const live = await createTerminalCore(76, 30);
	const replay = await createTerminalCore(initialColumns, initialRows);
	try {
		live.writeRaw(before);
		live.resize(40, 24);
		live.writeRaw(after);
		replayTerminal(replay, Buffer.concat([before, after]), history);
		const observed = snapshotGrid(replay);
		expect(gridLines(observed)[1]?.indexOf('!')).toBe(35);
		expect(
			Buffer.from(JSON.stringify(observed)).equals(Buffer.from(JSON.stringify(snapshotGrid(live)))),
		).toBe(true);
	} finally {
		live.dispose();
		replay.dispose();
	}
});
