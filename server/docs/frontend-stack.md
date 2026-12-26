# Frontend stack

The server uses React and strict TypeScript for sign-in, administrator invitations, Jobs history and two parts of the job builder. **Workload and inputs** handles template versions, task arrays and per-task parameters. **Spending limits** lets a consumer choose owner-funded execution, contribution credits or purchased USD. For paid jobs, it reads the maximum CPU rate per CPU-second and the spending cap for the whole run. It converts decimal text directly to integer micro-units and clears both amounts when the consumer changes the payment asset. [Spending controls in the Firefox demonstration](../evidence/README.md)

The builder still uses JavaScript for resource and pool selection, timing and recurrence, the review screen, and the quote, prepare and submit requests. Rust checks the authoritative rate and spending limits. The Firefox suite covers switching payment assets, editing a draft after validation errors and sending large caps exactly.

The installed client uses React TypeScript for pairing, session unlock, batch input registration, file upload, spending review and confirmation, interrupted batch recovery, saved batch history, progress filters and the Automation configuration screen. Other machine-control and dashboard screens still use JavaScript. Each application ships one production React bundle for its migrated screens.

Both CoreKarma applications use React components written in strict TypeScript. Vite builds the modules that Rust embeds and serves locally. The `server-ui` and `client-ui` repositories pin their build tools and UI dependencies in `frontend/package.json` and `frontend/package-lock.json`. Docker runtime images need only the compiled assets. [React build tools](https://react.dev/learn/build-a-react-app-from-scratch) · [TypeScript with React](https://www.typescriptlang.org/docs/handbook/react.html)

Use native HTML controls for ordinary buttons, links and inputs. The server sign-in selector uses radio buttons. The client batch filters use toggle buttons that support arrow, Home and End keys. Their colors, spacing, contrast and focus indicators come from the royal-blue server and light-blue client stylesheets. Each compiled JavaScript entry has a 256 KiB limit.

Keep transient state in the component that owns it. Continue using the existing authenticated Rust APIs for jobs, account access and billing. New production components go in `frontend/src/` as TSX. Migrate existing screens when changing their workflows. Keep their URLs, permission checks, pending states and keyboard behavior covered by browser tests.

Flux describes one-way data flow. If a workflow needs a store shared across screens, Redux Toolkit is the Redux project's recommended implementation. Both apps currently use React state and existing data services. [Redux Toolkit guidance](https://redux.js.org/introduction/why-rtk-is-redux-today)

Run the UI commands from the `server-ui` or `client-ui` checkout using
Node 24.20.0. The UI source can be checked independently of Rust.

```sh
npm --prefix frontend ci --ignore-scripts
npm --prefix frontend run check
npm --prefix frontend run build
npm --prefix frontend run check:bundle
```

With the backend checked out alongside it, run
`sh scripts/sync-embedded.sh ../server` or `sh scripts/sync-embedded.sh ../client`
from the corresponding UI repository. Use `--check` to verify the exported
snapshot before packaging.

`check` runs the TypeScript compiler. `build` updates the embedded module, third-party license file and inventory of bundled packages. `check:bundle` rebuilds them and compares their bytes with the checked-in assets. The Firefox suite exercises focus movement, keyboard selection and authenticated workflows. [Browser checks](../scripts/ui-smoke.mjs)
