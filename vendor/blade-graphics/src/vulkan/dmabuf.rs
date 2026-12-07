//! Ours (Kanto), not in the published crate: sampling a Linux dmabuf, such as a video
//! decoder's picture, without copying it. Only single-plane formats (R8, RG8) are taken:
//! an NV12 picture comes as two of them, its luma and its chroma. See KANTO_PATCH.md.
use ash::vk;
use std::os::fd::{AsRawFd as _, BorrowedFd, IntoRawFd as _};

/// What this device can import as dmabufs.
#[derive(Clone, Debug, Default)]
pub struct DmabufSupport {
    /// The device's DRM render node as (major, minor), when the driver says
    /// (VK_EXT_physical_device_drm).
    pub render_node: Option<(u32, u32)>,
    /// The DRM format modifiers this device can import and sample, per format.
    pub modifiers: Vec<(crate::TextureFormat, Vec<u64>)>,
}

impl DmabufSupport {
    /// Whether a plane in `format` laid out with `modifier` can be sampled here.
    pub fn can_sample(&self, format: crate::TextureFormat, modifier: u64) -> bool {
        self.modifiers
            .iter()
            .any(|(known, modifiers)| *known == format && modifiers.contains(&modifier))
    }
}

/// One plane of a dmabuf. The fd stays the caller's: importing duplicates it.
#[derive(Clone, Copy, Debug)]
pub struct DmabufPlane {
    pub fd: i32,
    pub offset: u64,
    pub pitch: u64,
    pub modifier: u64,
}

/// A dmabuf plane imported as a texture shaders can sample. Destroy it with
/// [`super::Context::destroy_dmabuf`] once the GPU is done with it.
#[derive(Debug)]
pub struct DmabufTexture {
    image: vk::Image,
    memory: vk::DeviceMemory,
    view: super::TextureView,
    /// The queue family that owns the picture between our draws.
    foreign: u32,
    family: u32,
}

impl DmabufTexture {
    pub fn view(&self) -> super::TextureView {
        self.view
    }
}

const FORMATS: [crate::TextureFormat; 2] =
    [crate::TextureFormat::R8Unorm, crate::TextureFormat::Rg8Unorm];

/// Device extensions dmabuf import needs, when the device has them all.
pub(super) fn extensions(
    supported: &[&std::ffi::CStr],
    api_version: u32,
) -> Option<Vec<&'static std::ffi::CStr>> {
    let mut needed = vec![
        vk::EXT_EXTERNAL_MEMORY_DMA_BUF_NAME,
        vk::EXT_IMAGE_DRM_FORMAT_MODIFIER_NAME,
    ];
    if api_version < vk::API_VERSION_1_2 {
        needed.push(vk::KHR_IMAGE_FORMAT_LIST_NAME);
    }
    if !needed.iter().all(|name| supported.contains(name)) {
        return None;
    }
    if supported.contains(&vk::EXT_QUEUE_FAMILY_FOREIGN_NAME) {
        needed.push(vk::EXT_QUEUE_FAMILY_FOREIGN_NAME);
    }
    Some(needed)
}

/// The render node and the importable modifiers of `phd`.
pub(super) unsafe fn support(
    instance: &super::Instance,
    phd: vk::PhysicalDevice,
    supported: &[&std::ffi::CStr],
) -> DmabufSupport {
    let render_node = if supported.contains(&vk::EXT_PHYSICAL_DEVICE_DRM_NAME) {
        let mut drm = vk::PhysicalDeviceDrmPropertiesEXT::default();
        let mut properties = vk::PhysicalDeviceProperties2KHR::default().push_next(&mut drm);
        instance
            .get_physical_device_properties2
            .get_physical_device_properties2(phd, &mut properties);
        (drm.has_render != 0).then_some((drm.render_major as u32, drm.render_minor as u32))
    } else {
        None
    };
    let modifiers = FORMATS
        .iter()
        .map(|&format| (format, modifiers(&instance.core, phd, format)))
        .collect();
    DmabufSupport {
        render_node,
        modifiers,
    }
}

/// The single-plane modifiers `format` can be sampled with and imported from a dmabuf.
unsafe fn modifiers(
    instance: &ash::Instance,
    phd: vk::PhysicalDevice,
    format: crate::TextureFormat,
) -> Vec<u64> {
    let vk_format = super::map_texture_format(format);
    let count = {
        let mut list = vk::DrmFormatModifierPropertiesListEXT::default();
        let mut properties = vk::FormatProperties2::default().push_next(&mut list);
        instance.get_physical_device_format_properties2(phd, vk_format, &mut properties);
        list.drm_format_modifier_count as usize
    };
    let mut all = vec![vk::DrmFormatModifierPropertiesEXT::default(); count];
    let count = {
        let mut list =
            vk::DrmFormatModifierPropertiesListEXT::default().drm_format_modifier_properties(&mut all);
        let mut properties = vk::FormatProperties2::default().push_next(&mut list);
        instance.get_physical_device_format_properties2(phd, vk_format, &mut properties);
        list.drm_format_modifier_count as usize
    };
    all.truncate(count);
    all.iter()
        .filter(|modifier| {
            modifier.drm_format_modifier_plane_count == 1
                && modifier
                    .drm_format_modifier_tiling_features
                    .contains(vk::FormatFeatureFlags::SAMPLED_IMAGE)
                && importable(instance, phd, vk_format, modifier.drm_format_modifier)
        })
        .map(|modifier| modifier.drm_format_modifier)
        .collect()
}

unsafe fn importable(
    instance: &ash::Instance,
    phd: vk::PhysicalDevice,
    format: vk::Format,
    modifier: u64,
) -> bool {
    let mut modifier_info = vk::PhysicalDeviceImageDrmFormatModifierInfoEXT::default()
        .drm_format_modifier(modifier)
        .sharing_mode(vk::SharingMode::EXCLUSIVE);
    let mut external_info = vk::PhysicalDeviceExternalImageFormatInfo::default()
        .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
    let info = vk::PhysicalDeviceImageFormatInfo2::default()
        .format(format)
        .ty(vk::ImageType::TYPE_2D)
        .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
        .usage(vk::ImageUsageFlags::SAMPLED)
        .push_next(&mut external_info)
        .push_next(&mut modifier_info);
    let mut external = vk::ExternalImageFormatProperties::default();
    let mut properties = vk::ImageFormatProperties2::default().push_next(&mut external);
    let known = instance
        .get_physical_device_image_format_properties2(phd, &info, &mut properties)
        .is_ok();
    known
        && external
            .external_memory_properties
            .external_memory_features
            .contains(vk::ExternalMemoryFeatureFlags::IMPORTABLE)
}

impl super::Context {
    /// What this device can import, or None when it lacks the extensions.
    pub fn dmabuf_support(&self) -> Option<&DmabufSupport> {
        self.dmabuf.as_ref()
    }

    /// Imports one dmabuf plane of `size` as a sampled texture in `format`. The memory is
    /// imported from a duplicate of the plane's fd, in a dedicated allocation.
    pub fn import_dmabuf(
        &self,
        plane: DmabufPlane,
        format: crate::TextureFormat,
        size: crate::Extent,
    ) -> Result<DmabufTexture, String> {
        let support = self.dmabuf.as_ref().ok_or("no dmabuf import on this device")?;
        if !support.can_sample(format, plane.modifier) {
            return Err(format!(
                "{format:?} with modifier {:#x} can't be sampled here",
                plane.modifier
            ));
        }
        let external_memory = self
            .device
            .external_memory
            .as_ref()
            .ok_or("no external memory on this device")?;
        let vk_format = super::map_texture_format(format);
        let layouts = [vk::SubresourceLayout {
            offset: plane.offset,
            size: 0,
            row_pitch: plane.pitch,
            array_pitch: 0,
            depth_pitch: 0,
        }];
        let mut explicit = vk::ImageDrmFormatModifierExplicitCreateInfoEXT::default()
            .drm_format_modifier(plane.modifier)
            .plane_layouts(&layouts);
        let mut external = vk::ExternalMemoryImageCreateInfo::default()
            .handle_types(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT);
        let info = vk::ImageCreateInfo::default()
            .image_type(vk::ImageType::TYPE_2D)
            .format(vk_format)
            .extent(vk::Extent3D {
                width: size.width,
                height: size.height,
                depth: 1,
            })
            .mip_levels(1)
            .array_layers(1)
            .samples(vk::SampleCountFlags::TYPE_1)
            .tiling(vk::ImageTiling::DRM_FORMAT_MODIFIER_EXT)
            .usage(vk::ImageUsageFlags::SAMPLED)
            .sharing_mode(vk::SharingMode::EXCLUSIVE)
            .initial_layout(vk::ImageLayout::UNDEFINED)
            .push_next(&mut external)
            .push_next(&mut explicit);
        let core = &self.device.core;
        let image = unsafe { core.create_image(&info, None) }
            .map_err(|err| format!("creating the image: {err}"))?;
        let memory = match unsafe { self.import_memory(external_memory, image, plane.fd) } {
            Ok(memory) => memory,
            Err(err) => {
                unsafe { core.destroy_image(image, None) };
                return Err(err);
            }
        };
        let view_info = vk::ImageViewCreateInfo::default()
            .image(image)
            .view_type(vk::ImageViewType::TYPE_2D)
            .format(vk_format)
            .subresource_range(vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            });
        let raw_view = match unsafe { core.create_image_view(&view_info, None) } {
            Ok(view) => view,
            Err(err) => {
                unsafe {
                    core.destroy_image(image, None);
                    core.free_memory(memory, None);
                }
                return Err(format!("creating the view: {err}"));
            }
        };
        Ok(DmabufTexture {
            image,
            memory,
            view: super::TextureView {
                raw: raw_view,
                target_size: [size.width as u16, size.height as u16],
                aspects: crate::TexelAspects::COLOR,
            },
            foreign: if self.dmabuf_foreign {
                vk::QUEUE_FAMILY_FOREIGN_EXT
            } else {
                vk::QUEUE_FAMILY_EXTERNAL
            },
            family: self.queue_family_index,
        })
    }

    /// Imports the memory behind `fd` for `image` and binds it.
    unsafe fn import_memory(
        &self,
        external_memory: &ash::khr::external_memory_fd::Device,
        image: vk::Image,
        fd: i32,
    ) -> Result<vk::DeviceMemory, String> {
        let core = &self.device.core;
        let mut fd_properties = vk::MemoryFdPropertiesKHR::default();
        external_memory
            .get_memory_fd_properties(
                vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT,
                fd,
                &mut fd_properties,
            )
            .map_err(|err| format!("reading the fd's memory: {err}"))?;
        let mut requirements = vk::MemoryRequirements2::default();
        core.get_image_memory_requirements2(
            &vk::ImageMemoryRequirementsInfo2::default().image(image),
            &mut requirements,
        );
        let types = requirements.memory_requirements.memory_type_bits
            & fd_properties.memory_type_bits;
        if types == 0 {
            return Err("no memory type fits both the image and the fd".to_string());
        }
        // Vulkan owns the duplicate once the allocation succeeds; until then it is ours.
        let owned = BorrowedFd::borrow_raw(fd)
            .try_clone_to_owned()
            .map_err(|err| format!("duplicating the fd: {err}"))?;
        let mut import = vk::ImportMemoryFdInfoKHR::default()
            .handle_type(vk::ExternalMemoryHandleTypeFlags::DMA_BUF_EXT)
            .fd(owned.as_raw_fd());
        let mut dedicated = vk::MemoryDedicatedAllocateInfo::default().image(image);
        let info = vk::MemoryAllocateInfo::default()
            .allocation_size(requirements.memory_requirements.size)
            .memory_type_index(types.trailing_zeros())
            .push_next(&mut import)
            .push_next(&mut dedicated);
        let memory = core
            .allocate_memory(&info, None)
            .map_err(|err| format!("importing the memory: {err}"))?;
        let _ = owned.into_raw_fd();
        if let Err(err) = core.bind_image_memory(image, memory, 0) {
            core.free_memory(memory, None);
            return Err(format!("binding the memory: {err}"));
        }
        Ok(memory)
    }

    /// Frees a texture [`Self::import_dmabuf`] made. The GPU must be done with it.
    pub fn destroy_dmabuf(&self, texture: DmabufTexture) {
        let core = &self.device.core;
        unsafe {
            core.destroy_image_view(texture.view.raw, None);
            core.destroy_image(texture.image, None);
            core.free_memory(texture.memory, None);
        }
    }
}

impl super::CommandEncoder {
    /// Takes `texture` from whoever wrote it (the video decoder) before a pass samples it.
    /// Record it outside of passes. The layout stays GENERAL: a transition from UNDEFINED
    /// could throw away what the decoder wrote.
    pub fn acquire_dmabuf(&mut self, texture: &DmabufTexture) {
        self.dmabuf_barrier(
            texture,
            texture.foreign,
            texture.family,
            vk::PipelineStageFlags::TOP_OF_PIPE,
            vk::PipelineStageFlags::FRAGMENT_SHADER,
        );
    }

    /// Hands `texture` back after the passes that sample it.
    pub fn release_dmabuf(&mut self, texture: &DmabufTexture) {
        self.dmabuf_barrier(
            texture,
            texture.family,
            texture.foreign,
            vk::PipelineStageFlags::FRAGMENT_SHADER,
            vk::PipelineStageFlags::BOTTOM_OF_PIPE,
        );
    }

    fn dmabuf_barrier(
        &mut self,
        texture: &DmabufTexture,
        from: u32,
        to: u32,
        src_stage: vk::PipelineStageFlags,
        dst_stage: vk::PipelineStageFlags,
    ) {
        let barrier = vk::ImageMemoryBarrier {
            src_access_mask: vk::AccessFlags::empty(),
            dst_access_mask: if to == texture.family {
                vk::AccessFlags::SHADER_READ
            } else {
                vk::AccessFlags::empty()
            },
            old_layout: vk::ImageLayout::GENERAL,
            new_layout: vk::ImageLayout::GENERAL,
            src_queue_family_index: from,
            dst_queue_family_index: to,
            image: texture.image,
            subresource_range: vk::ImageSubresourceRange {
                aspect_mask: vk::ImageAspectFlags::COLOR,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            },
            ..Default::default()
        };
        unsafe {
            self.device.core.cmd_pipeline_barrier(
                self.buffers[0].raw,
                src_stage,
                dst_stage,
                vk::DependencyFlags::empty(),
                &[],
                &[],
                &[barrier],
            );
        }
    }
}
