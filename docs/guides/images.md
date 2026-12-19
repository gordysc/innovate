# Images

The Images page lists every local Docker image, with pull, tag, and prune dialogs plus a four-tab inspector showing layer history, runtime configuration, and raw JSON.

<AppScreenshot
  name="image-layers"
  alt="Images page showing local Docker images on the left and the Layers tab of the inspector for postgres:17.6 on the right, with cleaned Dockerfile instructions and per-layer size bars"
  caption="The Layers tab strips BuildKit shell wrappers to highlight the Dockerfile instruction and disk share of each layer."
/>

## Filtering and sorting

- **Search**: filter by repository, tag, full or short ID, digest, or `dangling` / `<none>`. Press <kbd>Esc</kbd> to clear.
- **Usage filter**: switch between **All**, **In use**, and **Unused**.
- **Sort**: sort by **Repository**, **Tag**, **ID**, **Size**, **Created**, or **In use**. Dangling images carry a **Dangling** badge; images with multiple tags show a `+N` count badge.

Right-click any row for **Run container…**, **Tag…**, **Copy reference**, **Copy ID**, and **Remove…**.

## Pull and tag images

- **Pull image**: enter a reference such as `postgres:17`, `ghcr.io/org/app:v1`, or a digest reference (`repo@sha256:…`). When no registry or tag is provided, Docker defaults to `latest` on Docker Hub. Innovate validates the reference, looks up registry credentials from your Docker config (`credHelpers`, `credsStore`, or `auths`), and shows per-layer download and extraction progress inside the dialog and in the sidebar activity card.
- **Tag image**: adds another `repository:tag` name pointing at the same image ID without copying layers. Digest references (`@sha256:…`) are not allowed for tags.

## Image inspector

Clicking an image opens the inspector with quick actions to **Run container**, **Add tag**, **Copy reference**, and **Remove image**, across four tabs:

- **Details**: short ID, size, age, OS/architecture platform, author, all tags (with copy buttons), clickable list of containers using this image, digests, and labels.
- **Layers**: every layer in the image's history with cleaned Dockerfile instructions (`RUN`, `COPY`, `ENV`, `EXPOSE`, etc.), relative percentage and size bar, and total size.
- **Config**: entrypoint, default command, working folder, user, exposed ports, and image environment variables.
- **JSON**: formatted output of `docker inspect` with a **Copy JSON** button.

## Destructive actions

- **Remove image**: permanently deletes the image from your machine (you can pull it again later). If containers still reference the image or the image has multiple tags, Innovate explains why and offers an unchecked **Force remove anyway** option. Asks for confirmation first (unless **Confirm destructive actions** is turned off in [Settings](/guides/settings)).
- **Prune…**: opens an alert dialog with a preview of matching images and estimated disk space to free, letting you choose between:
  - **Dangling only** (default): removes untagged, unused images.
  - **All unused**: removes every image not referenced by a container.
  Because you choose the scope inside the dialog, **Prune…** always opens this confirmation dialog before deleting anything.
