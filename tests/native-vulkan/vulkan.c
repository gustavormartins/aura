/* SPDX-License-Identifier: GPL-3.0-or-later
 * Native Vulkan smoke test helper. Original synthetic workload only. */
#include <vulkan/vulkan.h>
#include <stdint.h>
#include <stdlib.h>
#include <stdio.h>
#include <string.h>

typedef struct {
    VkInstance instance;
    VkPhysicalDevice physical;
    VkDevice device;
    VkQueue queue;
    VkCommandPool pool;
    VkPipelineLayout layout;
    VkDeviceSize budget_limit, budget_used;
} SmokeContext;

typedef struct {
    VkPipeline pipeline;
} SmokePipeline;


/* Conservative synthetic memory budget: count explicit Vulkan allocations,
 * including readback, not driver-internal allocations. Single-threaded. */
#define SIMULATED_VRAM (UINT64_C(6) * 1024 * 1024 * 1024)

static int reserve_bytes(SmokeContext *c, VkDeviceSize bytes) {
    if (bytes > c->budget_limit - c->budget_used) return 0;
    c->budget_used += bytes;
    return 1;
}

static VkResult budget_allocate(SmokeContext *c, const VkMemoryAllocateInfo *info,
                                VkDeviceMemory *out, VkDeviceSize *charged) {
    if (!reserve_bytes(c, info->allocationSize)) return VK_ERROR_OUT_OF_DEVICE_MEMORY;
    VkResult result = vkAllocateMemory(c->device, info, NULL, out);
    if (result != VK_SUCCESS) {
        c->budget_used -= info->allocationSize;
        return result;
    }
    *charged = info->allocationSize;
    return VK_SUCCESS;
}

static void budget_free(SmokeContext *c, VkDeviceMemory mem, VkDeviceSize charged) {
    if (!mem) return;
    vkFreeMemory(c->device, mem, NULL);
    c->budget_used -= charged;
}

void smoke_close(SmokeContext *c) {
    if (!c) return;
    if (c->device) {
        (void)vkDeviceWaitIdle(c->device);
        if (c->layout) vkDestroyPipelineLayout(c->device, c->layout, NULL);
        if (c->pool) vkDestroyCommandPool(c->device, c->pool, NULL);
        vkDestroyDevice(c->device, NULL);
    }
    if (c->instance) vkDestroyInstance(c->instance, NULL);
    free(c);
}

SmokeContext *smoke_open(void) {
    SmokeContext *c = calloc(1, sizeof *c);
    if (!c) return NULL;
    c->budget_limit = SIMULATED_VRAM;
    VkPhysicalDevice *devices = NULL;
    VkApplicationInfo app = { .sType = VK_STRUCTURE_TYPE_APPLICATION_INFO,
        .pApplicationName = "Blohsh native Vulkan smoke", .apiVersion = VK_API_VERSION_1_0 };
    VkInstanceCreateInfo ii = { .sType = VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
        .pApplicationInfo = &app };
    if (vkCreateInstance(&ii, NULL, &c->instance) != VK_SUCCESS) goto fail;
    uint32_t count = 0;
    if (vkEnumeratePhysicalDevices(c->instance, &count, NULL) != VK_SUCCESS || !count) goto fail;
    devices = calloc(count, sizeof *devices);
    if (!devices) goto fail;
    if (vkEnumeratePhysicalDevices(c->instance, &count, devices) != VK_SUCCESS) goto fail;
    VkPhysicalDevice chosen = VK_NULL_HANDLE;
    uint32_t family = 0;
    const char *expected = getenv("SMOKE_REQUIRE_1660_SUPER");
    const int strict = expected && strcmp(expected, "1") == 0;
    for (uint32_t i = 0; i < count && !chosen; ++i) {
        VkPhysicalDeviceProperties candidate;
        vkGetPhysicalDeviceProperties(devices[i], &candidate);
        if (strict && (candidate.vendorID != 0x10de ||
                       candidate.deviceType != VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU ||
                       !strstr(candidate.deviceName, "GTX 1660 SUPER"))) continue;
        uint32_t n = 0;
        vkGetPhysicalDeviceQueueFamilyProperties(devices[i], &n, NULL);
        if (!n) continue;
        VkQueueFamilyProperties *props = calloc(n, sizeof *props);
        if (!props) goto fail;
        vkGetPhysicalDeviceQueueFamilyProperties(devices[i], &n, props);
        for (uint32_t j = 0; j < n; ++j) {
            if (props[j].queueCount && ((props[j].queueFlags & (VK_QUEUE_COMPUTE_BIT | VK_QUEUE_GRAPHICS_BIT)) ==
                                       (VK_QUEUE_COMPUTE_BIT | VK_QUEUE_GRAPHICS_BIT))) {
                chosen = devices[i]; family = j; break;
            }
        }
        free(props);
    }
    free(devices);
    devices = NULL;
    if (!chosen) {
        fprintf(stderr, "No matching Vulkan compute device%s\n", strict ? " (GTX 1660 SUPER required)" : "");
        goto fail;
    }
    c->physical = chosen;
    VkPhysicalDeviceProperties props;
    vkGetPhysicalDeviceProperties(chosen, &props);
    fprintf(stderr, "Vulkan smoke device: %s\n", props.deviceName);
    fprintf(stderr, "Vulkan vendor=%04x device=%04x driver=%u API=%u.%u.%u\n",
            props.vendorID, props.deviceID, props.driverVersion,
            VK_VERSION_MAJOR(props.apiVersion), VK_VERSION_MINOR(props.apiVersion),
            VK_VERSION_PATCH(props.apiVersion));
    VkPhysicalDeviceMemoryProperties memory;
    vkGetPhysicalDeviceMemoryProperties(chosen, &memory);
    for (uint32_t i = 0; i < memory.memoryHeapCount; ++i) {
        if (memory.memoryHeaps[i].flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT)
            fprintf(stderr, "Device-local heap %u: %llu bytes\n", i,
                    (unsigned long long)memory.memoryHeaps[i].size);
    }
    float priority = 1.0f;
    VkDeviceQueueCreateInfo qi = { .sType = VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
        .queueFamilyIndex = family, .queueCount = 1, .pQueuePriorities = &priority };
    VkDeviceCreateInfo di = { .sType = VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
        .queueCreateInfoCount = 1, .pQueueCreateInfos = &qi };
    if (vkCreateDevice(chosen, &di, NULL, &c->device) != VK_SUCCESS) goto fail;
    vkGetDeviceQueue(c->device, family, 0, &c->queue);
    VkCommandPoolCreateInfo pi = { .sType = VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
        .queueFamilyIndex = family };
    if (vkCreateCommandPool(c->device, &pi, NULL, &c->pool) != VK_SUCCESS) goto fail;
    VkPipelineLayoutCreateInfo li = { .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO };
    if (vkCreatePipelineLayout(c->device, &li, NULL, &c->layout) != VK_SUCCESS) goto fail;
    return c;
fail:
    free(devices);
    smoke_close(c);
    return NULL;
}

SmokePipeline *smoke_prepare(SmokeContext *c, const uint32_t *words, size_t bytes) {
    SmokePipeline *p = calloc(1, sizeof *p);
    if (!p) return NULL;
    VkShaderModule shader = VK_NULL_HANDLE;
    VkShaderModuleCreateInfo si = { .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
        .codeSize = bytes, .pCode = words };
    if (vkCreateShaderModule(c->device, &si, NULL, &shader) != VK_SUCCESS) {
        free(p); return NULL;
    }
    VkComputePipelineCreateInfo ci = { .sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,
        .stage = { .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
            .stage = VK_SHADER_STAGE_COMPUTE_BIT, .module = shader, .pName = "main" },
        .layout = c->layout };
    VkResult result = vkCreateComputePipelines(c->device, VK_NULL_HANDLE, 1, &ci, NULL, &p->pipeline);
    vkDestroyShaderModule(c->device, shader, NULL);
    if (result != VK_SUCCESS || !p->pipeline) {
        if (p->pipeline) vkDestroyPipeline(c->device, p->pipeline, NULL);
        free(p); return NULL;
    }
    return p;
}

void smoke_destroy(SmokeContext *c, SmokePipeline *p) {
    if (p) { vkDestroyPipeline(c->device, p->pipeline, NULL); free(p); }
}

int smoke_dispatch(SmokeContext *c, const SmokePipeline *p) {
    VkCommandBuffer cb;
    VkCommandBufferAllocateInfo ai = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
        .commandPool = c->pool, .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount = 1 };
    if (vkAllocateCommandBuffers(c->device, &ai, &cb) != VK_SUCCESS) return 0;
    VkCommandBufferBeginInfo bi = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
        .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT };
    int ok = 0;
    if (vkBeginCommandBuffer(cb, &bi) != VK_SUCCESS) goto done;
    vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_COMPUTE, p->pipeline);
    vkCmdDispatch(cb, 1, 1, 1);
    if (vkEndCommandBuffer(cb) != VK_SUCCESS) goto done;
    VkSubmitInfo submit = { .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
        .commandBufferCount = 1, .pCommandBuffers = &cb };
    if (vkQueueSubmit(c->queue, 1, &submit, VK_NULL_HANDLE) != VK_SUCCESS) goto done;
    ok = vkQueueWaitIdle(c->queue) == VK_SUCCESS;
done:
    vkFreeCommandBuffers(c->device, c->pool, 1, &cb);
    return ok;
}

/* Independent offscreen graphics test. All graphics resources and pipeline
 * state are created in prepare, and reused by each synchronous draw. */
enum { WIDTH = 16, HEIGHT = 16, PIXEL_BYTES = WIDTH * HEIGHT * 4 };
typedef struct {
    VkImage image;
    VkDeviceMemory image_mem;
    VkImageView view;
    VkRenderPass pass;
    VkFramebuffer fb;
    VkBuffer readback;
    VkDeviceMemory readback_mem;
    VkDeviceSize image_charge, readback_charge;
    VkPipeline pipeline;
} Graphics;

static int memory_type(SmokeContext *c, uint32_t bits, VkMemoryPropertyFlags flags, uint32_t *out) {
    VkPhysicalDeviceMemoryProperties p;
    vkGetPhysicalDeviceMemoryProperties(c->physical, &p);
    for (uint32_t i = 0; i < p.memoryTypeCount; ++i) {
        if ((bits & (1u << i)) && (p.memoryTypes[i].propertyFlags & flags) == flags) {
            *out = i; return 1;
        }
    }
    return 0;
}

void graphics_destroy(SmokeContext *c, Graphics *g) {
    if (!g) return;
    if (g->pipeline) vkDestroyPipeline(c->device, g->pipeline, NULL);
    if (g->fb) vkDestroyFramebuffer(c->device, g->fb, NULL);
    if (g->pass) vkDestroyRenderPass(c->device, g->pass, NULL);
    if (g->view) vkDestroyImageView(c->device, g->view, NULL);
    if (g->image) vkDestroyImage(c->device, g->image, NULL);
    budget_free(c, g->image_mem, g->image_charge);
    if (g->readback) vkDestroyBuffer(c->device, g->readback, NULL);
    budget_free(c, g->readback_mem, g->readback_charge);
    free(g);
}

Graphics *graphics_prepare(SmokeContext *c, const uint32_t *vert, size_t vert_bytes,
                          const uint32_t *frag, size_t frag_bytes) {
    Graphics *g = calloc(1, sizeof *g);
    if (!g) return NULL;
    VkShaderModule vs = VK_NULL_HANDLE, fs = VK_NULL_HANDLE;
    VkImageCreateInfo image = { .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
        .imageType = VK_IMAGE_TYPE_2D, .format = VK_FORMAT_R8G8B8A8_UNORM,
        .extent = { WIDTH, HEIGHT, 1 }, .mipLevels = 1, .arrayLayers = 1,
        .samples = VK_SAMPLE_COUNT_1_BIT, .tiling = VK_IMAGE_TILING_OPTIMAL,
        .usage = VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT,
        .sharingMode = VK_SHARING_MODE_EXCLUSIVE, .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED };
    if (vkCreateImage(c->device, &image, NULL, &g->image) != VK_SUCCESS) goto fail;
    VkMemoryRequirements req;
    vkGetImageMemoryRequirements(c->device, g->image, &req);
    uint32_t index;
    if (!memory_type(c, req.memoryTypeBits, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, &index)) goto fail;
    VkMemoryAllocateInfo alloc = { .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
        .allocationSize = req.size, .memoryTypeIndex = index };
    if (budget_allocate(c, &alloc, &g->image_mem, &g->image_charge) != VK_SUCCESS) goto fail;
    if (vkBindImageMemory(c->device, g->image, g->image_mem, 0) != VK_SUCCESS) goto fail;
    VkImageViewCreateInfo view = { .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
        .image = g->image, .viewType = VK_IMAGE_VIEW_TYPE_2D, .format = image.format,
        .subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 } };
    if (vkCreateImageView(c->device, &view, NULL, &g->view) != VK_SUCCESS) goto fail;
    VkBufferCreateInfo buffer = { .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
        .size = PIXEL_BYTES, .usage = VK_BUFFER_USAGE_TRANSFER_DST_BIT,
        .sharingMode = VK_SHARING_MODE_EXCLUSIVE };
    if (vkCreateBuffer(c->device, &buffer, NULL, &g->readback) != VK_SUCCESS) goto fail;
    vkGetBufferMemoryRequirements(c->device, g->readback, &req);
    if (!memory_type(c, req.memoryTypeBits,
        VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT, &index)) goto fail;
    alloc.allocationSize = req.size;
    alloc.memoryTypeIndex = index;
    if (budget_allocate(c, &alloc, &g->readback_mem, &g->readback_charge) != VK_SUCCESS) goto fail;
    if (vkBindBufferMemory(c->device, g->readback, g->readback_mem, 0) != VK_SUCCESS) goto fail;

    VkAttachmentDescription attachment = { .format = image.format, .samples = VK_SAMPLE_COUNT_1_BIT,
        .loadOp = VK_ATTACHMENT_LOAD_OP_CLEAR, .storeOp = VK_ATTACHMENT_STORE_OP_STORE,
        .stencilLoadOp = VK_ATTACHMENT_LOAD_OP_DONT_CARE, .stencilStoreOp = VK_ATTACHMENT_STORE_OP_DONT_CARE,
        .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED, .finalLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL };
    VkAttachmentReference color = { 0, VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL };
    VkSubpassDescription subpass = { .pipelineBindPoint = VK_PIPELINE_BIND_POINT_GRAPHICS,
        .colorAttachmentCount = 1, .pColorAttachments = &color };
    VkSubpassDependency deps[2] = {
        { .srcSubpass = VK_SUBPASS_EXTERNAL, .dstSubpass = 0,
          .srcStageMask = VK_PIPELINE_STAGE_TRANSFER_BIT, .dstStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
          .srcAccessMask = VK_ACCESS_TRANSFER_READ_BIT, .dstAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT },
        { .srcSubpass = 0, .dstSubpass = VK_SUBPASS_EXTERNAL,
          .srcStageMask = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT, .dstStageMask = VK_PIPELINE_STAGE_TRANSFER_BIT,
          .srcAccessMask = VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT, .dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT }
    };
    VkRenderPassCreateInfo pass = { .sType = VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO,
        .attachmentCount = 1, .pAttachments = &attachment, .subpassCount = 1,
        .pSubpasses = &subpass, .dependencyCount = 2, .pDependencies = deps };
    if (vkCreateRenderPass(c->device, &pass, NULL, &g->pass) != VK_SUCCESS) goto fail;
    VkFramebufferCreateInfo fb = { .sType = VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO,
        .renderPass = g->pass, .attachmentCount = 1, .pAttachments = &g->view,
        .width = WIDTH, .height = HEIGHT, .layers = 1 };
    if (vkCreateFramebuffer(c->device, &fb, NULL, &g->fb) != VK_SUCCESS) goto fail;

    VkShaderModuleCreateInfo shader = { .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
        .codeSize = vert_bytes, .pCode = vert };
    if (vkCreateShaderModule(c->device, &shader, NULL, &vs) != VK_SUCCESS) goto fail;
    shader.codeSize = frag_bytes; shader.pCode = frag;
    if (vkCreateShaderModule(c->device, &shader, NULL, &fs) != VK_SUCCESS) goto fail;
    VkPipelineShaderStageCreateInfo stages[2] = {
        { .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_VERTEX_BIT,
          .module = vs, .pName = "main" },
        { .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_FRAGMENT_BIT,
          .module = fs, .pName = "main" }
    };
    VkPipelineVertexInputStateCreateInfo vi = { .sType = VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO };
    VkPipelineInputAssemblyStateCreateInfo ia = { .sType = VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
        .topology = VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST };
    VkViewport viewport = { 0, 0, WIDTH, HEIGHT, 0, 1 };
    VkRect2D scissor = { { 0, 0 }, { WIDTH, HEIGHT } };
    VkPipelineViewportStateCreateInfo vp = { .sType = VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
        .viewportCount = 1, .pViewports = &viewport, .scissorCount = 1, .pScissors = &scissor };
    VkPipelineRasterizationStateCreateInfo raster = { .sType = VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
        .polygonMode = VK_POLYGON_MODE_FILL, .cullMode = VK_CULL_MODE_NONE,
        .frontFace = VK_FRONT_FACE_COUNTER_CLOCKWISE, .lineWidth = 1.0f };
    VkPipelineMultisampleStateCreateInfo ms = { .sType = VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
        .rasterizationSamples = VK_SAMPLE_COUNT_1_BIT };
    VkPipelineColorBlendAttachmentState blend_attachment = {
        .colorWriteMask = VK_COLOR_COMPONENT_R_BIT | VK_COLOR_COMPONENT_G_BIT |
                          VK_COLOR_COMPONENT_B_BIT | VK_COLOR_COMPONENT_A_BIT };
    VkPipelineColorBlendStateCreateInfo blend = { .sType = VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
        .attachmentCount = 1, .pAttachments = &blend_attachment };
    VkGraphicsPipelineCreateInfo pipeline = { .sType = VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
        .stageCount = 2, .pStages = stages, .pVertexInputState = &vi,
        .pInputAssemblyState = &ia, .pViewportState = &vp, .pRasterizationState = &raster,
        .pMultisampleState = &ms, .pColorBlendState = &blend,
        .layout = c->layout, .renderPass = g->pass, .subpass = 0 };
    if (vkCreateGraphicsPipelines(c->device, VK_NULL_HANDLE, 1, &pipeline, NULL, &g->pipeline) != VK_SUCCESS) goto fail;
    vkDestroyShaderModule(c->device, fs, NULL);
    vkDestroyShaderModule(c->device, vs, NULL);
    return g;
fail:
    if (fs) vkDestroyShaderModule(c->device, fs, NULL);
    if (vs) vkDestroyShaderModule(c->device, vs, NULL);
    graphics_destroy(c, g);
    return NULL;
}

int graphics_draw(SmokeContext *c, Graphics *g) {
    VkCommandBuffer cb;
    VkCommandBufferAllocateInfo ai = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
        .commandPool = c->pool, .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount = 1 };
    if (vkAllocateCommandBuffers(c->device, &ai, &cb) != VK_SUCCESS) return 0;
    int ok = 0;
    VkCommandBufferBeginInfo bi = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
        .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT };
    if (vkBeginCommandBuffer(cb, &bi) != VK_SUCCESS) goto done;
    VkClearValue clear = { .color = { .float32 = { 0, 0, 0, 1 } } };
    VkRenderPassBeginInfo begin = { .sType = VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO,
        .renderPass = g->pass, .framebuffer = g->fb,
        .renderArea = { { 0, 0 }, { WIDTH, HEIGHT } }, .clearValueCount = 1, .pClearValues = &clear };
    vkCmdBeginRenderPass(cb, &begin, VK_SUBPASS_CONTENTS_INLINE);
    vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_GRAPHICS, g->pipeline);
    vkCmdDraw(cb, 3, 1, 0, 0);
    vkCmdEndRenderPass(cb);
    VkBufferImageCopy copy = { .imageSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1 },
        .imageExtent = { WIDTH, HEIGHT, 1 } };
    vkCmdCopyImageToBuffer(cb, g->image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL, g->readback, 1, &copy);
    VkMemoryBarrier barrier = { .sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER,
        .srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT, .dstAccessMask = VK_ACCESS_HOST_READ_BIT };
    vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_HOST_BIT,
                         0, 1, &barrier, 0, NULL, 0, NULL);
    if (vkEndCommandBuffer(cb) != VK_SUCCESS) goto done;
    VkSubmitInfo submit = { .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &cb };
    if (vkQueueSubmit(c->queue, 1, &submit, VK_NULL_HANDLE) != VK_SUCCESS) goto done;
    if (vkQueueWaitIdle(c->queue) != VK_SUCCESS) goto done;
    void *mapped = NULL;
    if (vkMapMemory(c->device, g->readback_mem, 0, PIXEL_BYTES, 0, &mapped) != VK_SUCCESS) goto done;
    const unsigned char *p = mapped;
    ok = 1;
    for (size_t i = 0; i < PIXEL_BYTES; i += 4) {
        if (p[i] != 255 || p[i+1] != 0 || p[i+2] != 255 || p[i+3] != 255) {
            fprintf(stderr, "Unexpected pixel %zu: %u,%u,%u,%u\n", i/4,
                    (unsigned)p[i], (unsigned)p[i+1], (unsigned)p[i+2], (unsigned)p[i+3]);
            ok = 0; break;
        }
    }
    vkUnmapMemory(c->device, g->readback_mem);
done:
    vkFreeCommandBuffers(c->device, c->pool, 1, &cb);
    return ok;
}

/* Texture ownership: allocate/bind a sampled RGBA8 image and create its
 * view. Upload, sampling, mip generation and streaming are future work. */
typedef struct {
    VkImage image;
    VkDeviceMemory memory;
    VkImageView view;
    VkDeviceSize charge;
} Texture;

static void texture_destroy(SmokeContext *c, Texture *t) {
    if (!t) return;
    if (t->view) vkDestroyImageView(c->device, t->view, NULL);
    if (t->image) vkDestroyImage(c->device, t->image, NULL);
    budget_free(c, t->memory, t->charge);
    free(t);
}

static VkResult texture_create(SmokeContext *c, uint32_t width, uint32_t height, Texture **out) {
    *out = NULL;
    if (!width || !height) return VK_ERROR_INITIALIZATION_FAILED;
    Texture *t = calloc(1, sizeof *t);
    if (!t) return VK_ERROR_OUT_OF_HOST_MEMORY;
    VkImageCreateInfo ii = { .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
        .imageType = VK_IMAGE_TYPE_2D, .format = VK_FORMAT_R8G8B8A8_UNORM,
        .extent = { width, height, 1 }, .mipLevels = 1, .arrayLayers = 1,
        .samples = VK_SAMPLE_COUNT_1_BIT, .tiling = VK_IMAGE_TILING_OPTIMAL,
        .usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT,
        .sharingMode = VK_SHARING_MODE_EXCLUSIVE, .initialLayout = VK_IMAGE_LAYOUT_UNDEFINED };
    VkResult result = vkCreateImage(c->device, &ii, NULL, &t->image);
    if (result != VK_SUCCESS) goto fail;
    VkMemoryRequirements req;
    vkGetImageMemoryRequirements(c->device, t->image, &req);
    uint32_t index;
    if (!memory_type(c, req.memoryTypeBits, VK_MEMORY_PROPERTY_DEVICE_LOCAL_BIT, &index)) {
        result = VK_ERROR_FEATURE_NOT_PRESENT;
        goto fail;
    }
    VkMemoryAllocateInfo ai = { .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
        .allocationSize = req.size, .memoryTypeIndex = index };
    result = budget_allocate(c, &ai, &t->memory, &t->charge);
    if (result != VK_SUCCESS) goto fail;
    result = vkBindImageMemory(c->device, t->image, t->memory, 0);
    if (result != VK_SUCCESS) goto fail;
    VkImageViewCreateInfo vi = { .sType = VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
        .image = t->image, .viewType = VK_IMAGE_VIEW_TYPE_2D, .format = ii.format,
        .subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 1, 0, 1 } };
    result = vkCreateImageView(c->device, &vi, NULL, &t->view);
    if (result != VK_SUCCESS) goto fail;
    *out = t;
    return VK_SUCCESS;
fail:
    texture_destroy(c, t);
    return result;
}

/* Test real small allocations and simulate the boundary without allocating
 * six GiB of host RAM. The test reservation is accounting only. */
int texture_budget_test(void) {
    SmokeContext *c = smoke_open();
    if (!c) return 0;
    Texture *a = NULL, *b = NULL;
    VkDeviceSize simulated = 0;
    int ok = 0;
    if (c->budget_limit != SIMULATED_VRAM || c->budget_used != 0) goto done;
    if (texture_create(c, 64, 64, &a) != VK_SUCCESS || !a || !a->charge) goto done;
    VkDeviceSize first = a->charge;
    if (c->budget_used != first) goto done;
    if (texture_create(c, 64, 64, &b) != VK_SUCCESS || !b) goto done;
    if (c->budget_used != first + b->charge) goto done;
    texture_destroy(c, b); b = NULL;
    if (c->budget_used != first) goto done;
    simulated = c->budget_limit - c->budget_used;
    if (!reserve_bytes(c, simulated)) { simulated = 0; goto done; }
    if (c->budget_used != SIMULATED_VRAM) goto done;
    if (reserve_bytes(c, 1)) goto done;
    if (texture_create(c, 64, 64, &b) != VK_ERROR_OUT_OF_DEVICE_MEMORY || b) goto done;
    if (c->budget_used != SIMULATED_VRAM) goto done;
    c->budget_used -= simulated; simulated = 0;
    texture_destroy(c, a); a = NULL;
    if (c->budget_used != 0) goto done;
    if (texture_create(c, 64, 64, &a) != VK_SUCCESS) goto done;
    texture_destroy(c, a); a = NULL;
    if (c->budget_used != 0) goto done;
    if (reserve_bytes(c, UINT64_MAX)) goto done;
    fprintf(stderr, "6 GiB synthetic budget: allocation, release, exhaustion and recovery passed; first texture charge=%llu bytes.\n",
            (unsigned long long)first);
    ok = 1;
done:
    if (simulated) c->budget_used -= simulated;
    texture_destroy(c, a);
    texture_destroy(c, b);
    if (c->budget_used != 0) ok = 0;
    smoke_close(c);
    return ok;
}
