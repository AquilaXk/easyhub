import { createPackageWithOptions } from '@electron/asar';

export async function createAsarPackage(src, dest, options) {
  await createPackageWithOptions(src, dest, options);
}
