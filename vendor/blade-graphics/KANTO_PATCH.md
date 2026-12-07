# Dmabuf import

Source: crates.io `blade-graphics` 0.7.1 (MIT), checksum
`e71cfb73b98eb9f58ee84048aa1bdf4e7497fd20c141b57523499fa066b48fed`.

The live browser's VA-API decoder exports each picture as dmabufs (an R8 luma plane and
a GR88 chroma plane) and GPUI samples them where they are, with no read back. The
published crate's external memory import uses OPTIMAL tiling and enables neither
dma-buf nor modifier extensions, so it can't take a video decoder's tiled surfaces.

- `src/vulkan/dmabuf.rs` (new): `DmabufSupport` (the device's render node from
  VK_EXT_physical_device_drm, and per format the single-plane modifiers it can import
  and sample), `Context::import_dmabuf` (DRM_FORMAT_MODIFIER_EXT tiling with an
  explicit plane layout, memory imported from a duplicate of the fd with
  vkGetMemoryFdPropertiesKHR + VkImportMemoryFdInfoKHR in a dedicated allocation),
  `Context::destroy_dmabuf`, and `CommandEncoder::acquire_dmabuf` /
  `release_dmabuf` (queue family ownership from and back to the foreign or external
  family, layout GENERAL throughout).
- `src/vulkan/init.rs`: enables VK_EXT_external_memory_dma_buf,
  VK_EXT_image_drm_format_modifier, VK_KHR_image_format_list (before Vulkan 1.2) and
  VK_EXT_queue_family_foreign when the device has them, and reads the support above.
- `src/vulkan/mod.rs`: the module, its exports and the two `Context` fields.

All of it is left out on Windows. Nothing else differs from the published crate, except
that the README's two example pictures (`etc/ray-query.gif`, `etc/particles.png`, 2.5 MB)
are left out.
