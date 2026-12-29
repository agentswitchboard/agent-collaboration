# Run a preview

Once on this Mac, replace the two paths with your local checkouts and run
`node verification/preview/preview.ts setup --switchboard-dir /path/to/website --tui-dir /path/to/app`.
In the Router checkout under review, run `node verification/preview/preview.ts run`.
Open `preview-report.md` in the printed evidence folder. The first line under the heading says what went untested.
A failed or missing required check gives a nonzero exit. Failed app steps include the last screen when available.
The preview uses isolated ports, leaves the production Router, its ports and LaunchAgents alone, and cleans up on exit.
