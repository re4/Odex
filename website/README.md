# getodex.app

Static site for [Odex](https://github.com/re4/Odex) on Cloudflare Pages. The browser loads the screenshots, scripts, and typefaces from the site itself. Downloads go directly to GitHub Releases. The site uses [free static requests](https://developers.cloudflare.com/pages/functions/pricing/) and has no Functions or database bindings.

## Preview

Use Node.js 22 or later. From the repository root, run

```sh
cd website
npm ci
npm run check
npm run dev
```

Open [the local Pages preview](http://127.0.0.1:8788/). You can also open `dist/index.html` directly after building. Rebuild with `npm run build` when you change source files.

## Upload to Pages

For the RogueIntelligence sign-in preview, deploy the matching Rogue gateway and console first. The separate `getodex-rogue-pages.zip` includes the Windows installer under `downloads/`. Confirm the packaged version and signature before publishing it. Standard builds continue to use the published release in `release.json`.

1. In the Cloudflare dashboard, open **Workers & Pages** and create a **Pages** project using [Direct Upload](https://developers.cloudflare.com/pages/get-started/direct-upload/).
2. Name it `getodex` if available. Upload `getodex-pages.zip` or the built `dist` folder. The file `index.html` belongs at the root of the upload.
3. Check the assigned `pages.dev` preview. In the Pages project, open **Custom domains** and add `getodex.app`. The [apex domain](https://developers.cloudflare.com/pages/configuration/custom-domains/) must be an active zone in the same Cloudflare account with Cloudflare nameservers. Wait for the domain and certificate to become active.

To refresh the ZIP from PowerShell 7 in `website/`, run

```powershell
npm run check
Compress-Archive -Path dist/* -DestinationPath getodex-pages.zip -Force
```

For subsequent CLI uploads to the existing `getodex` Pages project, use `npx wrangler login` and `npm run deploy` on the production branch. If you used a different project name, update `name` in `wrangler.jsonc`.

## Git builds

Choose Git integration at project creation if you want automatic deployments. Cloudflare requires a new project to switch from Direct Upload to Git integration. Set the root directory to `website`, the build command to `npm run check`, and the output directory to `dist`. The build reads artwork from `../desktop/` and screenshots from `../docs/`, so use the full Odex repository.

## Updating the site

- Edit `public/`. The build fills the release links from `release.json`. Update the version and exact asset filename only after the [Windows installer](https://github.com/re4/Odex/releases) is published.
- The bookshop demo uses real Odex 0.2.7 windows, scripted model replies, and real Git edits. Check the Swarm preview wording when shipping a new desktop version.
- The model commands follow [the vLLM guide](../docs/vllm-setup.md). The demo does not run a model or send prompts.
- The build copies the licenses for Geist and Geist Mono into `dist/fonts/`.
