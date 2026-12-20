//! Windows `VK_KHR_surface` + `VK_KHR_win32_surface` + `VK_KHR_swapchain` presentation support.
//!
//! Supports multiple simultaneous Win32 windows sharing ONE [`VulkanRenderer`] (`VkInstance`,
//! `VkDevice`, pipelines, and glyph/image atlases) with zero CPU readback via on-GPU
//! `vkCmdCopyImage` + `vkQueuePresentKHR`.

#![cfg(target_os = "windows")]

use std::ffi::c_void;
use std::io;
use std::ptr;

use super::resources::cmd_transition;
use super::sys::*;
use super::{VulkanRenderer, check};
use crate::{DisplayList, FrameStats, RenderBackend};

pub(super) type FnCreateWin32SurfaceKhr = unsafe extern "C" fn(
    VkInstance,
    *const VkWin32SurfaceCreateInfoKHR,
    *const c_void,
    *mut VkSurfaceKHR,
) -> VkResult;
pub(super) type FnDestroySurfaceKhr = unsafe extern "C" fn(VkInstance, VkSurfaceKHR, *const c_void);
pub(super) type FnGetPhysSurfaceSupportKhr =
    unsafe extern "C" fn(VkPhysicalDevice, u32, VkSurfaceKHR, *mut VkBool32) -> VkResult;
pub(super) type FnGetPhysSurfaceCapsKhr =
    unsafe extern "C" fn(VkPhysicalDevice, VkSurfaceKHR, *mut VkSurfaceCapabilitiesKHR) -> VkResult;
pub(super) type FnGetPhysSurfaceFormatsKhr = unsafe extern "C" fn(
    VkPhysicalDevice,
    VkSurfaceKHR,
    *mut u32,
    *mut VkSurfaceFormatKHR,
) -> VkResult;
pub(super) type FnGetPhysSurfacePresentModesKhr =
    unsafe extern "C" fn(VkPhysicalDevice, VkSurfaceKHR, *mut u32, *mut u32) -> VkResult;

/// Instance-level `VK_KHR_surface` + `VK_KHR_win32_surface` function table.
#[derive(Clone, Copy)]
#[allow(clippy::struct_field_names)]
pub(super) struct Win32SurfaceFns {
    pub create_win32_surface_khr: FnCreateWin32SurfaceKhr,
    pub destroy_surface_khr: FnDestroySurfaceKhr,
    pub get_phys_surface_support_khr: FnGetPhysSurfaceSupportKhr,
    pub get_phys_surface_caps_khr: FnGetPhysSurfaceCapsKhr,
    pub get_phys_surface_formats_khr: FnGetPhysSurfaceFormatsKhr,
    pub get_phys_surface_present_modes_khr: FnGetPhysSurfacePresentModesKhr,
}

impl Win32SurfaceFns {
    /// Loads all `VK_KHR_surface` + `VK_KHR_win32_surface` instance entrypoints.
    pub unsafe fn load(lib: &VkLib, instance: VkInstance) -> Option<Self> {
        // SAFETY: caller guarantees `instance` is valid and extensions were enabled.
        unsafe {
            Some(Self {
                create_win32_surface_khr: lib.inst_sym(instance, c"vkCreateWin32SurfaceKHR")?,
                destroy_surface_khr: lib.inst_sym(instance, c"vkDestroySurfaceKHR")?,
                get_phys_surface_support_khr: lib
                    .inst_sym(instance, c"vkGetPhysicalDeviceSurfaceSupportKHR")?,
                get_phys_surface_caps_khr: lib
                    .inst_sym(instance, c"vkGetPhysicalDeviceSurfaceCapabilitiesKHR")?,
                get_phys_surface_formats_khr: lib
                    .inst_sym(instance, c"vkGetPhysicalDeviceSurfaceFormatsKHR")?,
                get_phys_surface_present_modes_khr: lib
                    .inst_sym(instance, c"vkGetPhysicalDeviceSurfacePresentModesKHR")?,
            })
        }
    }
}

/// Per-window Vulkan WSI swapchain attached to a native Win32 `HWND`.
pub(super) struct Win32Swapchain {
    surface: VkSurfaceKHR,
    swapchain: VkSwapchainKHR,
    images: Vec<VkImage>,
    extent: VkExtent2D,
    acquire_sem: VkSemaphore,
    present_sem: VkSemaphore,
    needs_recreate: bool,
}

impl VulkanRenderer {
    /// Returns `true` when `VK_KHR_win32_surface` + `VK_KHR_swapchain` are available for
    /// direct zero-readback GPU presentation on Windows.
    pub fn supports_win32_swapchain(&self) -> bool {
        self.win32_surface_fns.is_some()
            && self.fns.create_swapchain_khr.is_some()
            && self.fns.destroy_swapchain_khr.is_some()
            && self.fns.get_swapchain_images_khr.is_some()
            && self.fns.acquire_next_image_khr.is_some()
            && self.fns.queue_present_khr.is_some()
    }

    /// Creates and attaches a `VK_KHR_win32_surface` + `VK_KHR_swapchain` for `window_key`.
    pub fn attach_win32_surface(
        &mut self,
        window_key: u32,
        hwnd: isize,
        hinstance: isize,
        width: u32,
        height: u32,
    ) -> io::Result<()> {
        let sfns = self.win32_surface_fns.ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::Unsupported,
                "VK_KHR_win32_surface extension unavailable",
            )
        })?;
        if !self.supports_win32_swapchain() {
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "VK_KHR_swapchain extension unavailable",
            ));
        }
        // Clean up any prior surface under this key before attaching a new one.
        self.detach_win32_surface(window_key);

        let ci = VkWin32SurfaceCreateInfoKHR {
            s_type: VK_STRUCTURE_TYPE_WIN32_SURFACE_CREATE_INFO_KHR,
            p_next: ptr::null(),
            flags: 0,
            hinstance,
            hwnd,
        };
        let mut surface: VkSurfaceKHR = 0;
        // SAFETY: valid Win32 HWND + HINSTANCE provided by `Win32Platform::surface_handle`.
        check("vkCreateWin32SurfaceKHR", unsafe {
            (sfns.create_win32_surface_khr)(
                self.instance,
                &raw const ci,
                ptr::null(),
                &raw mut surface,
            )
        })?;

        let mut supported: VkBool32 = VK_FALSE;
        // SAFETY: verifying our graphics queue family can present to this Win32 surface.
        if let Err(err) = check("vkGetPhysicalDeviceSurfaceSupportKHR", unsafe {
            (sfns.get_phys_surface_support_khr)(
                self.phys_device,
                self.graphics_family,
                surface,
                &raw mut supported,
            )
        }) {
            // SAFETY: freeing newly created surface on error.
            unsafe { (sfns.destroy_surface_khr)(self.instance, surface, ptr::null()) };
            return Err(err);
        }
        if supported == VK_FALSE {
            // SAFETY: freeing newly created surface when queue family lacks present support.
            unsafe { (sfns.destroy_surface_khr)(self.instance, surface, ptr::null()) };
            return Err(io::Error::new(
                io::ErrorKind::Unsupported,
                "Vulkan graphics queue does not support Win32 surface presentation",
            ));
        }

        let sem_ci = VkSemaphoreCreateInfo {
            s_type: VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
        };
        let mut acquire_sem: VkSemaphore = 0;
        let mut present_sem: VkSemaphore = 0;
        // SAFETY: creating binary presentation synchronization semaphores.
        if let Err(err) = check("vkCreateSemaphore(acquire)", unsafe {
            (self.fns.create_semaphore)(
                self.device,
                &raw const sem_ci,
                ptr::null(),
                &raw mut acquire_sem,
            )
        })
        .and_then(|()| {
            check("vkCreateSemaphore(present)", unsafe {
                (self.fns.create_semaphore)(
                    self.device,
                    &raw const sem_ci,
                    ptr::null(),
                    &raw mut present_sem,
                )
            })
        }) {
            // SAFETY: cleaning up partially created semaphores and surface.
            unsafe {
                if acquire_sem != 0 {
                    (self.fns.destroy_semaphore)(self.device, acquire_sem, ptr::null());
                }
                if present_sem != 0 {
                    (self.fns.destroy_semaphore)(self.device, present_sem, ptr::null());
                }
                (sfns.destroy_surface_khr)(self.instance, surface, ptr::null());
            }
            return Err(err);
        }

        let mut sc = Win32Swapchain {
            surface,
            swapchain: 0,
            images: Vec::new(),
            extent: VkExtent2D {
                width: width.max(1),
                height: height.max(1),
            },
            acquire_sem,
            present_sem,
            needs_recreate: true,
        };
        if let Err(err) = self.rebuild_win32_swapchain(&mut sc, width.max(1), height.max(1)) {
            self.destroy_win32_swapchain_entry(&sc);
            return Err(err);
        }
        self.win32_swapchains.insert(window_key, sc);
        Ok(())
    }

    /// Destroys the swapchain and `VkSurfaceKHR` attached to `window_key`.
    pub fn detach_win32_surface(&mut self, window_key: u32) {
        if let Some(sc) = self.win32_swapchains.remove(&window_key) {
            // SAFETY: waiting device idle so no presentation commands reference this swapchain.
            let _ = unsafe { (self.fns.device_wait_idle)(self.device) };
            self.destroy_win32_swapchain_entry(&sc);
        }
    }

    pub(super) fn destroy_all_win32_surfaces(&mut self) {
        let entries: Vec<Win32Swapchain> = self.win32_swapchains.drain().map(|(_, v)| v).collect();
        for sc in &entries {
            self.destroy_win32_swapchain_entry(sc);
        }
    }

    fn destroy_win32_swapchain_entry(&self, sc: &Win32Swapchain) {
        // SAFETY: caller ensured device is idle before destroying swapchain, semaphores, and surface.
        unsafe {
            if sc.swapchain != 0
                && let Some(destroy_sc) = self.fns.destroy_swapchain_khr
            {
                destroy_sc(self.device, sc.swapchain, ptr::null());
            }
            if sc.acquire_sem != 0 {
                (self.fns.destroy_semaphore)(self.device, sc.acquire_sem, ptr::null());
            }
            if sc.present_sem != 0 {
                (self.fns.destroy_semaphore)(self.device, sc.present_sem, ptr::null());
            }
            if sc.surface != 0
                && let Some(sfns) = self.win32_surface_fns
            {
                (sfns.destroy_surface_khr)(self.instance, sc.surface, ptr::null());
            }
        }
    }

    fn rebuild_win32_swapchain(
        &self,
        sc: &mut Win32Swapchain,
        desired_w: u32,
        desired_h: u32,
    ) -> io::Result<()> {
        let sfns = self
            .win32_surface_fns
            .ok_or_else(|| io::Error::other("missing Win32SurfaceFns"))?;
        let create_sc = self
            .fns
            .create_swapchain_khr
            .ok_or_else(|| io::Error::other("missing vkCreateSwapchainKHR"))?;
        let destroy_sc = self
            .fns
            .destroy_swapchain_khr
            .ok_or_else(|| io::Error::other("missing vkDestroySwapchainKHR"))?;
        let get_imgs = self
            .fns
            .get_swapchain_images_khr
            .ok_or_else(|| io::Error::other("missing vkGetSwapchainImagesKHR"))?;

        // SAFETY: waiting device idle before retiring any previous swapchain for this surface.
        check("vkDeviceWaitIdle", unsafe {
            (self.fns.device_wait_idle)(self.device)
        })?;

        let mut caps = VkSurfaceCapabilitiesKHR::default();
        // SAFETY: querying Win32 surface capabilities.
        check("vkGetPhysicalDeviceSurfaceCapabilitiesKHR", unsafe {
            (sfns.get_phys_surface_caps_khr)(self.phys_device, sc.surface, &raw mut caps)
        })?;

        let extent = if caps.current_extent.width != u32::MAX && caps.current_extent.width > 0 {
            caps.current_extent
        } else {
            VkExtent2D {
                width: desired_w.clamp(
                    caps.min_image_extent.width.max(1),
                    caps.max_image_extent.width.max(1),
                ),
                height: desired_h.clamp(
                    caps.min_image_extent.height.max(1),
                    caps.max_image_extent.height.max(1),
                ),
            }
        };
        if extent.width == 0 || extent.height == 0 {
            // Minimized window — defer swapchain recreation until restored.
            sc.needs_recreate = true;
            return Ok(());
        }

        // Pick B8G8R8A8_SRGB (matching our SDF pipeline output) or fallback to B8G8R8A8_UNORM.
        let mut fmt_count = 0_u32;
        // SAFETY: querying surface format count.
        let _ = unsafe {
            (sfns.get_phys_surface_formats_khr)(
                self.phys_device,
                sc.surface,
                &raw mut fmt_count,
                ptr::null_mut(),
            )
        };
        let mut formats = vec![VkSurfaceFormatKHR::default(); fmt_count as usize];
        if fmt_count > 0 {
            // SAFETY: populating surface formats.
            let _ = unsafe {
                (sfns.get_phys_surface_formats_khr)(
                    self.phys_device,
                    sc.surface,
                    &raw mut fmt_count,
                    formats.as_mut_ptr(),
                )
            };
        }
        let chosen_fmt = formats
            .iter()
            .copied()
            .find(|f| {
                f.format == VK_FORMAT_B8G8R8A8_SRGB
                    && f.color_space == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR
            })
            .or_else(|| {
                formats
                    .iter()
                    .copied()
                    .find(|f| f.format == VK_FORMAT_B8G8R8A8_UNORM)
            })
            .or_else(|| formats.first().copied())
            .unwrap_or(VkSurfaceFormatKHR {
                format: VK_FORMAT_B8G8R8A8_SRGB,
                color_space: VK_COLOR_SPACE_SRGB_NONLINEAR_KHR,
            });

        // Prefer FIFO (tear-free vsync, lowest power / idle GPU).
        let mut mode_count = 0_u32;
        // SAFETY: querying present modes.
        let _ = unsafe {
            (sfns.get_phys_surface_present_modes_khr)(
                self.phys_device,
                sc.surface,
                &raw mut mode_count,
                ptr::null_mut(),
            )
        };
        let mut modes = vec![VK_PRESENT_MODE_FIFO_KHR; mode_count as usize];
        if mode_count > 0 {
            // SAFETY: populating present modes.
            let _ = unsafe {
                (sfns.get_phys_surface_present_modes_khr)(
                    self.phys_device,
                    sc.surface,
                    &raw mut mode_count,
                    modes.as_mut_ptr(),
                )
            };
        }
        let present_mode = if modes.contains(&VK_PRESENT_MODE_FIFO_KHR) {
            VK_PRESENT_MODE_FIFO_KHR
        } else if modes.contains(&VK_PRESENT_MODE_MAILBOX_KHR) {
            VK_PRESENT_MODE_MAILBOX_KHR
        } else {
            VK_PRESENT_MODE_IMMEDIATE_KHR
        };

        let mut min_images = caps.min_image_count.max(2);
        if caps.max_image_count > 0 && min_images > caps.max_image_count {
            min_images = caps.max_image_count;
        }
        let pre_transform =
            if (caps.supported_transforms & VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR) != 0 {
                VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR
            } else {
                caps.current_transform
            };

        let old_swapchain = sc.swapchain;
        let sci = VkSwapchainCreateInfoKHR {
            s_type: VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR,
            p_next: ptr::null(),
            flags: 0,
            surface: sc.surface,
            min_image_count: min_images,
            image_format: chosen_fmt.format,
            image_color_space: chosen_fmt.color_space,
            image_extent: extent,
            image_array_layers: 1,
            image_usage: VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT,
            image_sharing_mode: VK_SHARING_MODE_EXCLUSIVE,
            queue_family_index_count: 0,
            p_queue_family_indices: ptr::null(),
            pre_transform,
            composite_alpha: VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR,
            present_mode,
            clipped: VK_TRUE,
            old_swapchain,
        };

        let mut new_sc: VkSwapchainKHR = 0;
        // SAFETY: creating KHR swapchain for Win32 surface.
        check("vkCreateSwapchainKHR", unsafe {
            create_sc(self.device, &raw const sci, ptr::null(), &raw mut new_sc)
        })?;
        if old_swapchain != 0 {
            // SAFETY: destroying retired swapchain after replacement succeeded.
            unsafe { destroy_sc(self.device, old_swapchain, ptr::null()) };
        }

        let mut img_count = 0_u32;
        // SAFETY: querying swapchain image count.
        check("vkGetSwapchainImagesKHR(count)", unsafe {
            get_imgs(self.device, new_sc, &raw mut img_count, ptr::null_mut())
        })?;
        let mut images = vec![0_u64; img_count as usize];
        // SAFETY: retrieving swapchain image handles.
        check("vkGetSwapchainImagesKHR", unsafe {
            get_imgs(self.device, new_sc, &raw mut img_count, images.as_mut_ptr())
        })?;

        sc.swapchain = new_sc;
        sc.images = images;
        sc.extent = extent;
        sc.needs_recreate = false;
        Ok(())
    }

    /// Renders `list` for `window_key` and presents directly to its `VK_KHR_win32_surface`
    /// swapchain on GPU (zero CPU readback).
    pub fn present_to_win32_surface(
        &mut self,
        window_key: u32,
        physical_width: u32,
        physical_height: u32,
        scale_factor: f32,
        list: &DisplayList,
    ) -> io::Result<FrameStats> {
        let w = physical_width.max(1);
        let h = physical_height.max(1);

        // Temporarily take the window's swapchain entry so we can mutate `self` cleanly.
        let mut sc = self.win32_swapchains.remove(&window_key).ok_or_else(|| {
            io::Error::new(
                io::ErrorKind::NotFound,
                format!("no Win32 Vulkan surface attached for window {window_key}"),
            )
        })?;

        let result = (|| -> io::Result<FrameStats> {
            if sc.needs_recreate
                || sc.swapchain == 0
                || sc.extent.width != w
                || sc.extent.height != h
            {
                self.rebuild_win32_swapchain(&mut sc, w, h)?;
                if sc.needs_recreate || sc.swapchain == 0 {
                    return Ok(FrameStats::default());
                }
            }

            let rw = sc.extent.width;
            let rh = sc.extent.height;
            self.select_window_surface(window_key, rw, rh, scale_factor)?;
            let stats = self.render(list)?;

            let acquire_fn = self
                .fns
                .acquire_next_image_khr
                .ok_or_else(|| io::Error::other("missing vkAcquireNextImageKHR"))?;
            let present_fn = self
                .fns
                .queue_present_khr
                .ok_or_else(|| io::Error::other("missing vkQueuePresentKHR"))?;

            let mut image_idx = 0_u32;
            // SAFETY: acquiring next swapchain image signaled via `acquire_sem`.
            let acq_res = unsafe {
                acquire_fn(
                    self.device,
                    sc.swapchain,
                    u64::MAX,
                    sc.acquire_sem,
                    0,
                    &raw mut image_idx,
                )
            };
            if acq_res == VK_ERROR_OUT_OF_DATE_KHR {
                sc.needs_recreate = true;
                return Ok(stats);
            }
            if acq_res != VK_SUCCESS && acq_res != VK_SUBOPTIMAL_KHR {
                check("vkAcquireNextImageKHR", acq_res)?;
            }

            let dst_img = sc.images[image_idx as usize];
            let target = &mut self.targets[self.active_target];
            let src_img = target.image;
            let src_old_layout = target.layout;

            // Record on-GPU copy from our rendered optimal-tiling target into the swapchain image.
            check("vkResetCommandBuffer(present)", unsafe {
                (self.fns.reset_command_buffer)(self.cmd_buf, 0)
            })?;
            check("vkResetFences(present)", unsafe {
                (self.fns.reset_fences)(self.device, 1, &raw const self.fence)
            })?;
            let begin = VkCommandBufferBeginInfo {
                s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
                p_next: ptr::null(),
                flags: VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
                p_inheritance_info: ptr::null(),
            };
            // SAFETY: recording GPU-to-GPU image copy command buffer.
            check("vkBeginCommandBuffer(present)", unsafe {
                (self.fns.begin_command_buffer)(self.cmd_buf, &raw const begin)
            })?;

            cmd_transition(
                &self.fns,
                self.cmd_buf,
                src_img,
                src_old_layout,
                VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
            );
            cmd_transition(
                &self.fns,
                self.cmd_buf,
                dst_img,
                VK_IMAGE_LAYOUT_UNDEFINED,
                VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
            );

            let copy = VkImageCopy {
                src_subresource: VkImageSubresourceLayers {
                    aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                src_offset: VkOffset3D::default(),
                dst_subresource: VkImageSubresourceLayers {
                    aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                    mip_level: 0,
                    base_array_layer: 0,
                    layer_count: 1,
                },
                dst_offset: VkOffset3D::default(),
                extent: VkExtent3D {
                    width: rw,
                    height: rh,
                    depth: 1,
                },
            };
            // SAFETY: both images have matching extents `(rw, rh)` and compatible 32-bit BGRA formats.
            unsafe {
                (self.fns.cmd_copy_image)(
                    self.cmd_buf,
                    src_img,
                    VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                    dst_img,
                    VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                    1,
                    &raw const copy,
                );
            }

            cmd_transition(
                &self.fns,
                self.cmd_buf,
                dst_img,
                VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
            );
            target.layout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;

            // SAFETY: ending copy command buffer.
            check("vkEndCommandBuffer(present)", unsafe {
                (self.fns.end_command_buffer)(self.cmd_buf)
            })?;

            let wait_stage = VK_PIPELINE_STAGE_TRANSFER_BIT;
            let submit = VkSubmitInfo {
                s_type: VK_STRUCTURE_TYPE_SUBMIT_INFO,
                p_next: ptr::null(),
                wait_semaphore_count: 1,
                p_wait_semaphores: &raw const sc.acquire_sem,
                p_wait_dst_stage_mask: &raw const wait_stage,
                command_buffer_count: 1,
                p_command_buffers: &raw const self.cmd_buf,
                signal_semaphore_count: 1,
                p_signal_semaphores: &raw const sc.present_sem,
            };
            // SAFETY: submitting copy with acquire/present semaphores and fence.
            check("vkQueueSubmit(present)", unsafe {
                (self.fns.queue_submit)(self.queue, 1, &raw const submit, self.fence)
            })?;

            let present_info = VkPresentInfoKHR {
                s_type: VK_STRUCTURE_TYPE_PRESENT_INFO_KHR,
                p_next: ptr::null(),
                wait_semaphore_count: 1,
                p_wait_semaphores: &raw const sc.present_sem,
                swapchain_count: 1,
                p_swapchains: &raw const sc.swapchain,
                p_image_indices: &raw const image_idx,
                p_results: ptr::null_mut(),
            };
            // SAFETY: presenting acquired swapchain image after `present_sem` signals.
            let pres_res = unsafe { present_fn(self.queue, &raw const present_info) };
            // SAFETY: wait on fence so reusable `cmd_buf` and `acquire_sem` are idle for next frame.
            check("vkWaitForFences(present)", unsafe {
                (self.fns.wait_for_fences)(self.device, 1, &raw const self.fence, VK_TRUE, u64::MAX)
            })?;

            if pres_res == VK_ERROR_OUT_OF_DATE_KHR || pres_res == VK_SUBOPTIMAL_KHR {
                sc.needs_recreate = true;
            } else {
                check("vkQueuePresentKHR", pres_res)?;
            }

            Ok(stats)
        })();

        self.win32_swapchains.insert(window_key, sc);
        result
    }
}
