import { engineCall, readable } from "./engineTools";
import { imageChoices, type ImageModelsChecked, type ImageRoute, type RoleModel } from "./imageModels";
import { inventoryRows, legacyInventoryNotice, requestInventory } from "./roleInventory";

interface ImageListing { models: RoleModel[]; checked?: ImageModelsChecked }

/** Scan once on request, then combine the purpose-specific list with the regular catalog and
 * resolved route for compatibility with older engines. Keep cached choices on a scan failure. */
export async function discoverImageModels<Route extends ImageRoute = ImageRoute>(root: string, refresh = false) {
  let warning = "";
  const listInventory = (force = false) => requestInventory<RoleModel>(root, "image", force);
  const inventory = await listInventory(refresh).catch(e => {
    warning = readable(e);
    return refresh ? listInventory().catch(() => null) : null;
  });
  if (inventory?.inventory_version === 1) {
    const route = await engineCall<Route>("image_settings", undefined, root);
    return { route, rows: inventoryRows(inventory.models, "image"), warning, notice: "", checked: inventory.checked };
  }
  const list = (force = false) => engineCall<ImageListing>("list_models", {
    purpose: "image", ...(force ? { refresh: true } : {}),
  }, root);
  const cached = () => list().catch(e => {
    warning ||= readable(e);
    return { models: [] } as ImageListing;
  });
  const image = inventory ?? (refresh && !warning ? await list(true).catch(e => { warning = readable(e); return cached(); }) : await cached());
  const [route, catalog] = await Promise.all([
    engineCall<Route>("image_settings", undefined, root),
    engineCall<{ models: RoleModel[] }>("list_models", undefined, root).catch(() => ({ models: [] })),
  ]);
  return { route, rows: imageChoices(image.models ?? [], catalog.models ?? [], route), checked: image.checked, warning, notice: legacyInventoryNotice };
}
