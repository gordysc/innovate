# Volumes and networks

Innovate provides dedicated pages for managing persistent Docker volumes and Docker networks.

## Volumes

The **Volumes** page lists named and anonymous Docker volumes, their driver, measured size, creation time, and which containers mount them.

<AppScreenshot
  name="volume-details"
  alt="Volumes page listing five volumes with shop-postgres-data selected and the inspector showing driver, scope, size, mount point, mounting container link, labels, and driver options"
  caption="The Volumes inspector links directly to every container mounting the volume."
/>

### Finding and measuring volumes

- **Search**: matches volume name, driver, mount point, container names, or `anonymous`. Press <kbd>Esc</kbd> to clear.
- **Anonymous volumes switch**: shows or hides Docker's auto-generated 64-character anonymous volumes. This stays in sync with **Show anonymous volumes** in [Settings](/guides/settings).
- **Measure sizes**: Docker does not return per-volume disk sizes on standard list calls. Innovate runs a background disk usage check (`/system/df?verbose=true`) after connecting; while any volume is still unmeasured, sizes show as `—` (always sorted to the bottom) and you can click **Measure sizes** in the toolbar or **Measure disk usage** in the inspector.
- **Create volume**: click **+ Create volume** to create a named volume with a driver (default `local`) and optional key/value labels.
- **Inspector**: displays driver, scope, size, creation time, copyable mount point path, clickable **Used by** container links, labels, and driver options.

### Destructive volume actions

- **Remove volume**: permanently deletes all data stored in the volume—it cannot be recovered or pulled back. If containers mount the volume, Innovate lists them and provides an unchecked **Force remove anyway** option. Asks for confirmation first (unless **Confirm destructive actions** is turned off in [Settings](/guides/settings)).
- **Prune…**: opens an alert dialog that defaults to **Anonymous volumes only**, leaving named volumes untouched. Checking **Also delete unused named volumes** switches the dialog to a red danger callout listing every named volume that will be permanently deleted, and changes the button label to **Permanently delete volumes**. Because you choose the scope inside the dialog, **Prune…** always opens this confirmation dialog before deleting anything.

## Networks

The **Networks** page lists built-in and custom Docker networks, their driver, primary subnet, connected container count, and scope.

<AppScreenshot
  name="network-details"
  alt="Networks page with aspire-session-network-Shop selected and the inspector showing subnet, gateway, connected containers with IP and MAC addresses, disconnect buttons, and a Connect picker"
  caption="Inspect subnets, connected containers, and attach or detach containers live from the Networks inspector."
/>

### Creating and connecting networks

- **Search**: filters by network name, driver, scope, ID, subnet, gateway, member container name, IPv4 address, or `built-in`. Press <kbd>Esc</kbd> to clear.
- **Create network**: click **+ Create network** to create a custom network with a driver (**Bridge**, **Overlay**, **Macvlan**, or **IPvlan**), optional IPv4 or IPv6 CIDR subnet (for example, `172.28.0.0/16` or `fd00::/64`), **Internal** (no external access), and **Attachable** options.
- **Inspector**: shows ID, driver, scope, creation time, flags (**Internal**, **Attachable**, **IPv6**), subnets and gateways, connected containers (with IPv4, IPv6, and MAC addresses and clickable links to [Containers](/guides/containers)), and labels.
- **Connect a container**: on any network other than `host` and `none`, pick an unattached container from the **Connect a container** dropdown and click **Connect**.
- **Built-in networks**: `bridge`, `host`, and `none` are tagged **Built-in** and cannot be removed.

### Destructive network actions

All destructive network actions ask for confirmation first (unless **Confirm destructive actions** is turned off in [Settings](/guides/settings)):

- **Disconnect** (unplug icon on a connected container): immediately detaches the container from the network, dropping its active connections on that network. You can reconnect it later.
- **Remove network**: removes a custom network so containers can no longer join it. If containers are still connected, Innovate warns that Docker requires disconnecting them first.
- **Prune…**: lists unused custom networks (up to 6 named in the prompt) and removes all unused custom networks. Built-in networks (`bridge`, `host`, `none`) are never touched.
