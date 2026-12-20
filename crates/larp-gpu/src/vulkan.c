/* SPDX-License-Identifier: GPL-3.0-or-later
 * Native Vulkan backend for the Linux probe and regression tests. Original synthetic workload only. */
#define _POSIX_C_SOURCE 200809L
#include <unistd.h>
#include <time.h>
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
    VkPipelineCache cache;
    VkDeviceSize budget_limit, budget_used;
    uint32_t pipeline_calls;
    int use_heap_budget;
    unsigned char workload[32];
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

/* The process-wide cap also protects drivers without EXT_memory_budget.
 * Apply a separate, live per-heap check before charging an allocation. */
static int heap_available(SmokeContext *c, uint32_t type, VkDeviceSize bytes, int report) {
    if (!c->use_heap_budget) return 1;
    VkPhysicalDeviceMemoryBudgetPropertiesEXT budget = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_BUDGET_PROPERTIES_EXT };
    VkPhysicalDeviceMemoryProperties2 props = {
        .sType = VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_MEMORY_PROPERTIES_2, .pNext = &budget };
    vkGetPhysicalDeviceMemoryProperties2(c->physical, &props);
    for (uint32_t i = 0; i < props.memoryProperties.memoryHeapCount; ++i) {
        if (!(props.memoryProperties.memoryHeaps[i].flags & VK_MEMORY_HEAP_DEVICE_LOCAL_BIT)) continue;
        if (report) {
            fprintf(stderr, "Local heap %u budget=%llu usage=%llu bytes\n", i,
                    (unsigned long long)budget.heapBudget[i], (unsigned long long)budget.heapUsage[i]);
        } else if (props.memoryProperties.memoryTypes[type].heapIndex == i) {
            VkDeviceSize limit = budget.heapBudget[i] - budget.heapBudget[i] / 10;
            return budget.heapUsage[i] <= limit && bytes <= limit - budget.heapUsage[i];
        }
    }
    return 1;
}

void smoke_report_memory(SmokeContext *c) {
    fprintf(stderr, "prepared_explicit_bytes=%llu dynamic_budget=%d\n",
            (unsigned long long)c->budget_used, c->use_heap_budget);
    heap_available(c, 0, 0, 1);
}

static uint64_t monotonic_ns(void) {
    struct timespec t;
    if (clock_gettime(CLOCK_MONOTONIC, &t) != 0) return 0;
    return (uint64_t)t.tv_sec * UINT64_C(1000000000) + t.tv_nsec;
}

static void report_create(const char *stage, uint64_t start) {
    uint64_t end = monotonic_ns();
    if (start && end >= start)
        fprintf(stderr, "driver_%s_create_ns=%llu\n", stage, (unsigned long long)(end - start));
}

static VkResult budget_allocate(SmokeContext *c, const VkMemoryAllocateInfo *info,
                                VkDeviceMemory *out, VkDeviceSize *charged) {
    if (!heap_available(c, info->memoryTypeIndex, info->allocationSize, 0) ||
        !reserve_bytes(c, info->allocationSize)) return VK_ERROR_OUT_OF_DEVICE_MEMORY;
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
        if (c->cache) vkDestroyPipelineCache(c->device, c->cache, NULL);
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
        .pApplicationName = "Blohsh native Vulkan smoke", .apiVersion = VK_API_VERSION_1_1 };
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
    uint32_t extensions = 0;
    if (props.apiVersion >= VK_API_VERSION_1_1 &&
        vkEnumerateDeviceExtensionProperties(chosen, NULL, &extensions, NULL) == VK_SUCCESS && extensions) {
        VkExtensionProperties *list = calloc(extensions, sizeof *list);
        if (!list) goto fail;
        if (vkEnumerateDeviceExtensionProperties(chosen, NULL, &extensions, list) == VK_SUCCESS) {
            for (uint32_t i = 0; i < extensions; ++i)
                if (!strcmp(list[i].extensionName, VK_EXT_MEMORY_BUDGET_EXTENSION_NAME))
                    c->use_heap_budget = 1;
        }
        free(list);
    }
    if (c->use_heap_budget) heap_available(c, 0, 0, 1);
    else fprintf(stderr, "No live heap budget; explicit allocation cap only.\n");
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
    VkPipelineCacheCreateInfo cache = { .sType = VK_STRUCTURE_TYPE_PIPELINE_CACHE_CREATE_INFO };
    if (vkCreatePipelineCache(c->device, &cache, NULL, &c->cache) != VK_SUCCESS) goto fail;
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
    c->pipeline_calls++;
    uint64_t create_start = monotonic_ns();
    VkResult result = vkCreateComputePipelines(c->device, c->cache, 1, &ci, NULL, &p->pipeline);
    report_create("compute", create_start);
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
typedef struct Texture Texture;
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
    Texture *texture;
    int generated_mips;
    VkSampler sampler;
    VkDescriptorSetLayout set_layout;
    VkDescriptorPool descriptor_pool;
    VkDescriptorSet descriptor;
    VkPipelineLayout sampled_layout;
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

/* Texture ownership: allocate/bind a sampled RGBA8 image and create its
 * view. Upload, sampling, mip generation and streaming are future work. */
struct Texture {
    VkImage image;
    VkDeviceMemory memory;
    VkImageView view;
    VkDeviceSize charge;
};

static void texture_destroy(SmokeContext *c, Texture *t) {
    if (!t) return;
    if (t->view) vkDestroyImageView(c->device, t->view, NULL);
    if (t->image) vkDestroyImage(c->device, t->image, NULL);
    budget_free(c, t->memory, t->charge);
    free(t);
}

static VkResult texture_create(SmokeContext *c, uint32_t width, uint32_t height, uint32_t levels, Texture **out) {
    *out = NULL;
    if (!width || !height || !levels) return VK_ERROR_INITIALIZATION_FAILED;
    Texture *t = calloc(1, sizeof *t);
    if (!t) return VK_ERROR_OUT_OF_HOST_MEMORY;
    VkImageCreateInfo ii = { .sType = VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
        .imageType = VK_IMAGE_TYPE_2D, .format = VK_FORMAT_R8G8B8A8_UNORM,
        .extent = { width, height, 1 }, .mipLevels = levels, .arrayLayers = 1,
        .samples = VK_SAMPLE_COUNT_1_BIT, .tiling = VK_IMAGE_TILING_OPTIMAL,
        .usage = VK_IMAGE_USAGE_SAMPLED_BIT | VK_IMAGE_USAGE_TRANSFER_DST_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT,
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
        .subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, levels, 0, 1 } };
    result = vkCreateImageView(c->device, &vi, NULL, &t->view);
    if (result != VK_SUCCESS) goto fail;
    *out = t;
    return VK_SUCCESS;
fail:
    texture_destroy(c, t);
    return result;
}


/* Upload a synthetic precomputed 4x4 / 2x2 / 1x1 mip chain.
 * Every level has a distinct exact RGBA color, including alpha. */
static VkResult texture_upload_mips(SmokeContext *c, Texture *t, int generate) {
    if (generate) {
        VkFormatProperties props;
        vkGetPhysicalDeviceFormatProperties(c->physical, VK_FORMAT_R8G8B8A8_UNORM, &props);
        const VkFormatFeatureFlags required = VK_FORMAT_FEATURE_BLIT_SRC_BIT |
            VK_FORMAT_FEATURE_BLIT_DST_BIT | VK_FORMAT_FEATURE_SAMPLED_IMAGE_FILTER_LINEAR_BIT;
        if ((props.optimalTilingFeatures & required) != required) return VK_ERROR_FORMAT_NOT_SUPPORTED;
    }
    VkBuffer staging = VK_NULL_HANDLE;
    VkDeviceMemory mem = VK_NULL_HANDLE;
    VkDeviceSize charge = 0;
    VkCommandBuffer cb = VK_NULL_HANDLE;
    VkResult result;
    enum { BYTES = 84 };
    VkBufferCreateInfo bi = { .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
        .size = BYTES, .usage = VK_BUFFER_USAGE_TRANSFER_SRC_BIT,
        .sharingMode = VK_SHARING_MODE_EXCLUSIVE };
    result = vkCreateBuffer(c->device, &bi, NULL, &staging);
    if (result != VK_SUCCESS) goto done;
    VkMemoryRequirements req;
    vkGetBufferMemoryRequirements(c->device, staging, &req);
    uint32_t index;
    if (!memory_type(c, req.memoryTypeBits,
        VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT, &index)) {
        result = VK_ERROR_FEATURE_NOT_PRESENT; goto done;
    }
    VkMemoryAllocateInfo ai = { .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
        .allocationSize = req.size, .memoryTypeIndex = index };
    result = budget_allocate(c, &ai, &mem, &charge);
    if (result != VK_SUCCESS) goto done;
    result = vkBindBufferMemory(c->device, staging, mem, 0);
    if (result != VK_SUCCESS) goto done;
    void *mapped = NULL;
    result = vkMapMemory(c->device, mem, 0, BYTES, 0, &mapped);
    if (result != VK_SUCCESS) goto done;
    unsigned char *p = mapped;
    for (size_t i = 0; i < 21; ++i) {
        p[i*4] = i < 16 ? 255 : 0;
        p[i*4+1] = i >= 16 && i < 20 ? 255 : 0;
        p[i*4+2] = i == 20 ? 255 : 0;
        p[i*4+3] = 255;
        if (generate) {
            /* Only base level uploaded. Two red texels in the bottom-right
             * quadrant: level 1 averages to 127/128, level 2 to ~32. */
            p[i*4] = (i == 10 || i == 15) ? 255 : 0;
            p[i*4+1] = p[i*4+2] = 0;
        }
    }
    vkUnmapMemory(c->device, mem);
    VkCommandBufferAllocateInfo cai = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
        .commandPool = c->pool, .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount = 1 };
    result = vkAllocateCommandBuffers(c->device, &cai, &cb);
    if (result != VK_SUCCESS) { cb = VK_NULL_HANDLE; goto done; }
    VkCommandBufferBeginInfo begin = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
        .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT };
    result = vkBeginCommandBuffer(cb, &begin);
    if (result != VK_SUCCESS) goto done;
    VkImageMemoryBarrier barrier = { .sType = VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
        .dstAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT,
        .oldLayout = VK_IMAGE_LAYOUT_UNDEFINED, .newLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
        .srcQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED, .dstQueueFamilyIndex = VK_QUEUE_FAMILY_IGNORED,
        .image = t->image, .subresourceRange = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 3, 0, 1 } };
    vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT,
        0, 0, NULL, 0, NULL, 1, &barrier);
    VkBufferImageCopy copies[3] = {
        { .bufferOffset = 0, .imageSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, 0, 0, 1 }, .imageExtent = {4,4,1} },
        { .bufferOffset = 64, .imageSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, 1, 0, 1 }, .imageExtent = {2,2,1} },
        { .bufferOffset = 80, .imageSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, 2, 0, 1 }, .imageExtent = {1,1,1} }
    };
    vkCmdCopyBufferToImage(cb, staging, t->image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, generate ? 1 : 3, copies);
    if (generate) {
        for (uint32_t level = 1; level < 3; ++level) {
            barrier.subresourceRange.baseMipLevel = level - 1;
            barrier.subresourceRange.levelCount = 1;
            barrier.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
            barrier.dstAccessMask = VK_ACCESS_TRANSFER_READ_BIT;
            barrier.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
            barrier.newLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
            vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_TRANSFER_BIT,
                0, 0, NULL, 0, NULL, 1, &barrier);
            int32_t from = 4 >> (level - 1), to = 4 >> level;
            VkImageBlit blit = {
                .srcSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, level - 1, 0, 1 },
                .srcOffsets = {{0,0,0},{from,from,1}},
                .dstSubresource = { VK_IMAGE_ASPECT_COLOR_BIT, level, 0, 1 },
                .dstOffsets = {{0,0,0},{to,to,1}} };
            vkCmdBlitImage(cb, t->image, VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                t->image, VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL, 1, &blit, VK_FILTER_LINEAR);
            barrier.srcAccessMask = VK_ACCESS_TRANSFER_READ_BIT;
            barrier.dstAccessMask = VK_ACCESS_SHADER_READ_BIT;
            barrier.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL;
            barrier.newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
            vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
                0, 0, NULL, 0, NULL, 1, &barrier);
        }
        barrier.subresourceRange.baseMipLevel = 2;
        barrier.subresourceRange.levelCount = 1;
    }
    barrier.srcAccessMask = VK_ACCESS_TRANSFER_WRITE_BIT;
    barrier.dstAccessMask = VK_ACCESS_SHADER_READ_BIT;
    barrier.oldLayout = VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;
    barrier.newLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL;
    vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_TRANSFER_BIT, VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
        0, 0, NULL, 0, NULL, 1, &barrier);
    result = vkEndCommandBuffer(cb);
    if (result != VK_SUCCESS) goto done;
    VkSubmitInfo submit = { .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO,
        .commandBufferCount = 1, .pCommandBuffers = &cb };
    result = vkQueueSubmit(c->queue, 1, &submit, VK_NULL_HANDLE);
    if (result == VK_SUCCESS) result = vkQueueWaitIdle(c->queue);
done:
    if (cb) vkFreeCommandBuffers(c->device, c->pool, 1, &cb);
    if (staging) vkDestroyBuffer(c->device, staging, NULL);
    budget_free(c, mem, charge);
    return result;
}

void graphics_destroy(SmokeContext *c, Graphics *g) {
    if (!g) return;
    if (g->pipeline) vkDestroyPipeline(c->device, g->pipeline, NULL);
    if (g->sampled_layout) vkDestroyPipelineLayout(c->device, g->sampled_layout, NULL);
    if (g->descriptor_pool) vkDestroyDescriptorPool(c->device, g->descriptor_pool, NULL);
    if (g->set_layout) vkDestroyDescriptorSetLayout(c->device, g->set_layout, NULL);
    if (g->sampler) vkDestroySampler(c->device, g->sampler, NULL);
    texture_destroy(c, g->texture);
    if (g->fb) vkDestroyFramebuffer(c->device, g->fb, NULL);
    if (g->pass) vkDestroyRenderPass(c->device, g->pass, NULL);
    if (g->view) vkDestroyImageView(c->device, g->view, NULL);
    if (g->image) vkDestroyImage(c->device, g->image, NULL);
    budget_free(c, g->image_mem, g->image_charge);
    if (g->readback) vkDestroyBuffer(c->device, g->readback, NULL);
    budget_free(c, g->readback_mem, g->readback_charge);
    free(g);
}

static Graphics *graphics_prepare_mode(SmokeContext *c, const uint32_t *vert, size_t vert_bytes,
                          const uint32_t *frag, size_t frag_bytes, int sampled) {
    Graphics *g = calloc(1, sizeof *g);
    if (!g) return NULL;
    VkShaderModule vs = VK_NULL_HANDLE, fs = VK_NULL_HANDLE;

    if (sampled) {
        g->generated_mips = sampled == 2;
        if (texture_create(c, 4, 4, 3, &g->texture) != VK_SUCCESS) goto fail;
        if (texture_upload_mips(c, g->texture, g->generated_mips) != VK_SUCCESS) goto fail;
        VkSamplerCreateInfo sampler = { .sType = VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
            .magFilter = VK_FILTER_NEAREST, .minFilter = VK_FILTER_NEAREST,
            .mipmapMode = VK_SAMPLER_MIPMAP_MODE_NEAREST,
            .addressModeU = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
            .addressModeV = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
            .addressModeW = VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE, .maxLod = 2.0f };
        if (vkCreateSampler(c->device, &sampler, NULL, &g->sampler) != VK_SUCCESS) goto fail;
        VkDescriptorSetLayoutBinding binding = { .binding = 0,
            .descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
            .descriptorCount = 1, .stageFlags = VK_SHADER_STAGE_FRAGMENT_BIT };
        VkDescriptorSetLayoutCreateInfo si = { .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
            .bindingCount = 1, .pBindings = &binding };
        if (vkCreateDescriptorSetLayout(c->device, &si, NULL, &g->set_layout) != VK_SUCCESS) goto fail;
        VkPipelineLayoutCreateInfo li = { .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
            .setLayoutCount = 1, .pSetLayouts = &g->set_layout };
        if (vkCreatePipelineLayout(c->device, &li, NULL, &g->sampled_layout) != VK_SUCCESS) goto fail;
        VkDescriptorPoolSize size = { VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, 1 };
        VkDescriptorPoolCreateInfo pi = { .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
            .maxSets = 1, .poolSizeCount = 1, .pPoolSizes = &size };
        if (vkCreateDescriptorPool(c->device, &pi, NULL, &g->descriptor_pool) != VK_SUCCESS) goto fail;
        VkDescriptorSetAllocateInfo ai = { .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
            .descriptorPool = g->descriptor_pool, .descriptorSetCount = 1, .pSetLayouts = &g->set_layout };
        if (vkAllocateDescriptorSets(c->device, &ai, &g->descriptor) != VK_SUCCESS) goto fail;
        VkDescriptorImageInfo info = { .sampler = g->sampler, .imageView = g->texture->view,
            .imageLayout = VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL };
        VkWriteDescriptorSet write = { .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
            .dstSet = g->descriptor, .dstBinding = 0, .descriptorCount = 1,
            .descriptorType = VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER, .pImageInfo = &info };
        vkUpdateDescriptorSets(c->device, 1, &write, 0, NULL);
    }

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
        .layout = g->sampled_layout ? g->sampled_layout : c->layout, .renderPass = g->pass, .subpass = 0 };
    c->pipeline_calls++;
    uint64_t create_start = monotonic_ns();
    if (vkCreateGraphicsPipelines(c->device, c->cache, 1, &pipeline, NULL, &g->pipeline) != VK_SUCCESS) goto fail;
    report_create("graphics", create_start);
    vkDestroyShaderModule(c->device, fs, NULL);
    vkDestroyShaderModule(c->device, vs, NULL);
    return g;
fail:
    if (fs) vkDestroyShaderModule(c->device, fs, NULL);
    if (vs) vkDestroyShaderModule(c->device, vs, NULL);
    graphics_destroy(c, g);
    return NULL;
}

Graphics *graphics_prepare(SmokeContext *c, const uint32_t *vert, size_t vb, const uint32_t *frag, size_t fb) {
    return graphics_prepare_mode(c, vert, vb, frag, fb, 0);
}

Graphics *graphics_prepare_sampled(SmokeContext *c, const uint32_t *vert, size_t vb, const uint32_t *frag, size_t fb) {
    return graphics_prepare_mode(c, vert, vb, frag, fb, 1);
}

Graphics *graphics_prepare_generated(SmokeContext *c, const uint32_t *vert, size_t vb, const uint32_t *frag, size_t fb) {
    return graphics_prepare_mode(c, vert, vb, frag, fb, 2);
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
    if (g->descriptor) vkCmdBindDescriptorSets(cb, VK_PIPELINE_BIND_POINT_GRAPHICS,
        g->sampled_layout, 0, 1, &g->descriptor, 0, NULL);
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
        size_t x = (i/4) % WIDTH;
        unsigned char r = 255, green = 0, blue = 255;
        if (g->texture) {
            r = x < 5 ? 255 : 0;
            green = x >= 5 && x < 10 ? 255 : 0;
            blue = x >= 10 ? 255 : 0;
        }
        int tolerance = 0;
        if (g->generated_mips) {
            r = x < 5 ? 255 : x < 10 ? 128 : 32;
            green = blue = 0;
            tolerance = x < 5 ? 0 : 1;
        }
        if (abs((int)p[i] - (int)r) > tolerance || p[i+1] != green || p[i+2] != blue || p[i+3] != 255) {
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

/* Test real small allocations and simulate the boundary without allocating
 * six GiB of host RAM. The test reservation is accounting only. */
int texture_budget_test(void) {
    SmokeContext *c = smoke_open();
    if (!c) return 0;
    Texture *a = NULL, *b = NULL;
    VkDeviceSize simulated = 0;
    int ok = 0;
    if (c->budget_limit != SIMULATED_VRAM || c->budget_used != 0) goto done;
    if (texture_create(c, 64, 64, 1, &a) != VK_SUCCESS || !a || !a->charge) goto done;
    VkDeviceSize first = a->charge;
    if (c->budget_used != first) goto done;
    if (texture_create(c, 64, 64, 1, &b) != VK_SUCCESS || !b) goto done;
    if (c->budget_used != first + b->charge) goto done;
    texture_destroy(c, b); b = NULL;
    if (c->budget_used != first) goto done;
    simulated = c->budget_limit - c->budget_used;
    if (!reserve_bytes(c, simulated)) { simulated = 0; goto done; }
    if (c->budget_used != SIMULATED_VRAM) goto done;
    if (reserve_bytes(c, 1)) goto done;
    if (texture_create(c, 64, 64, 1, &b) != VK_ERROR_OUT_OF_DEVICE_MEMORY || b) goto done;
    if (c->budget_used != SIMULATED_VRAM) goto done;
    c->budget_used -= simulated; simulated = 0;
    texture_destroy(c, a); a = NULL;
    if (c->budget_used != 0) goto done;
    if (texture_create(c, 64, 64, 1, &a) != VK_SUCCESS) goto done;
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

/* Experimental, private test-cache file. Native-endian Vulkan payload and
 * explicit outer identity; never import blobs from untrusted sources.
 * This is not a production cache directory, locking or crash-safe writer. */
enum { CACHE_MAX = 16 * 1024 * 1024, CACHE_HEADER = 72 };
static void cache_identity(SmokeContext *c, unsigned char out[CACHE_HEADER]) {
    VkPhysicalDeviceProperties p;
    vkGetPhysicalDeviceProperties(c->physical, &p);
    const uint32_t fields[6] = { 0x424c5043, 2, p.vendorID, p.deviceID, p.driverVersion, p.apiVersion };
    memcpy(out, fields, sizeof fields);
    memcpy(out + sizeof fields, p.pipelineCacheUUID, VK_UUID_SIZE);
    memcpy(out + 40, c->workload, sizeof c->workload);
}

uint32_t smoke_pipeline_calls(const SmokeContext *c) {
    return c->pipeline_calls;
}

void smoke_workload(SmokeContext *c, const unsigned char key[32]) {
    memcpy(c->workload, key, sizeof c->workload);
}

static int valid_vulkan_cache_header(SmokeContext *c, const unsigned char *data, size_t size) {
    /* Vulkan's version-one cache header is encoded little-endian. */
    if (size < 32) return 0;
    uint32_t v[4] = {0};
    for (size_t i = 0; i < 4; ++i)
        for (size_t j = 0; j < 4; ++j) v[i] |= (uint32_t)data[i*4+j] << (8*j);
    VkPhysicalDeviceProperties p;
    vkGetPhysicalDeviceProperties(c->physical, &p);
    return v[0] == 32 && v[1] == VK_PIPELINE_CACHE_HEADER_VERSION_ONE &&
           v[2] == p.vendorID && v[3] == p.deviceID &&
           memcmp(data + 16, p.pipelineCacheUUID, VK_UUID_SIZE) == 0;
}

int smoke_cache_save(SmokeContext *c, const char *path) {
    size_t n = 0;
    if (vkGetPipelineCacheData(c->device, c->cache, &n, NULL) != VK_SUCCESS ||
        n < 32 || n > CACHE_MAX) return 0;
    unsigned char *data = malloc(n);
    if (!data) return 0;
    int ok = 0;
    if (vkGetPipelineCacheData(c->device, c->cache, &n, data) != VK_SUCCESS ||
        !valid_vulkan_cache_header(c, data, n)) goto done;
    unsigned char header[CACHE_HEADER];
    cache_identity(c, header);
    char *tmp = malloc(strlen(path) + sizeof ".XXXXXX");
    if (!tmp) goto done;
    sprintf(tmp, "%s.XXXXXX", path);
    int fd = mkstemp(tmp);
    if (fd < 0) { free(tmp); goto done; }
    FILE *f = fdopen(fd, "wb");
    if (!f) { close(fd); unlink(tmp); free(tmp); goto done; }
    ok = fwrite(header, 1, sizeof header, f) == sizeof header &&
         fwrite(data, 1, n, f) == n;
    if (fclose(f) != 0) ok = 0;
    if (ok && rename(tmp, path) != 0) ok = 0;
    if (!ok) unlink(tmp);
    free(tmp);
done:
    free(data);
    return ok;
}

int smoke_cache_load(SmokeContext *c, const char *path) {
    FILE *f = fopen(path, "rb");
    if (!f) return 0;
    int ok = 0;
    unsigned char expected[CACHE_HEADER], actual[CACHE_HEADER];
    unsigned char *data = NULL;
    cache_identity(c, expected);
    if (fread(actual, 1, sizeof actual, f) != sizeof actual ||
        memcmp(expected, actual, sizeof expected)) goto done;
    if (fseek(f, 0, SEEK_END) != 0) goto done;
    long length = ftell(f);
    if (length < CACHE_HEADER + 32 || length > CACHE_HEADER + CACHE_MAX) goto done;
    if (fseek(f, CACHE_HEADER, SEEK_SET) != 0) goto done;
    size_t n = (size_t)length - CACHE_HEADER;
    data = malloc(n);
    if (!data) goto done;
    if (fread(data, 1, n, f) != n || !valid_vulkan_cache_header(c, data, n)) goto done;
    VkPipelineCacheCreateInfo info = { .sType = VK_STRUCTURE_TYPE_PIPELINE_CACHE_CREATE_INFO,
        .initialDataSize = n, .pInitialData = data };
    VkPipelineCache loaded = VK_NULL_HANDLE;
    if (vkCreatePipelineCache(c->device, &info, NULL, &loaded) != VK_SUCCESS) goto done;
    vkDestroyPipelineCache(c->device, c->cache, NULL);
    c->cache = loaded;
    ok = 1;
done:
    fclose(f);
    free(data);
    return ok;
}

/* Observable synthetic scalar ABI. A single storage-buffer word is written
 * by the translated shader; all resources and pipeline precede dispatch. */
static int buffer_result_test(const uint32_t *words, size_t bytes, const uint32_t *initial, const uint32_t *expected, uint32_t count) {
    if (!count || count > 33) return 0;
    VkDeviceSize size = (VkDeviceSize)count * sizeof(uint32_t);
    SmokeContext *c = smoke_open();
    if (!c) return 0;
    VkBuffer buffer = VK_NULL_HANDLE;
    VkDeviceMemory mem = VK_NULL_HANDLE;
    VkDeviceSize charge = 0;
    VkDescriptorSetLayout set_layout = VK_NULL_HANDLE;
    VkDescriptorPool pool = VK_NULL_HANDLE;
    VkPipelineLayout layout = VK_NULL_HANDLE;
    VkShaderModule shader = VK_NULL_HANDLE;
    VkPipeline pipeline = VK_NULL_HANDLE;
    VkCommandBuffer cb = VK_NULL_HANDLE;
    int ok = 0;
    VkBufferCreateInfo bi = { .sType = VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO, .size = size,
        .usage = VK_BUFFER_USAGE_STORAGE_BUFFER_BIT, .sharingMode = VK_SHARING_MODE_EXCLUSIVE };
    if (vkCreateBuffer(c->device, &bi, NULL, &buffer) != VK_SUCCESS) goto done;
    VkMemoryRequirements req;
    vkGetBufferMemoryRequirements(c->device, buffer, &req);
    uint32_t index;
    if (!memory_type(c, req.memoryTypeBits, VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT |
        VK_MEMORY_PROPERTY_HOST_COHERENT_BIT, &index)) goto done;
    VkMemoryAllocateInfo mi = { .sType = VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
        .allocationSize = req.size, .memoryTypeIndex = index };
    if (budget_allocate(c, &mi, &mem, &charge) != VK_SUCCESS ||
        vkBindBufferMemory(c->device, buffer, mem, 0) != VK_SUCCESS) goto done;
    void *mapped = NULL;
    if (vkMapMemory(c->device, mem, 0, size, 0, &mapped) != VK_SUCCESS) goto done;
    if (initial) memcpy(mapped, initial, (size_t)size);
    else memset(mapped, 0xff, (size_t)size);
    vkUnmapMemory(c->device, mem);
    VkDescriptorSetLayoutBinding binding = { .binding = 0, .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
        .descriptorCount = 1, .stageFlags = VK_SHADER_STAGE_COMPUTE_BIT };
    VkDescriptorSetLayoutCreateInfo si = { .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
        .bindingCount = 1, .pBindings = &binding };
    if (vkCreateDescriptorSetLayout(c->device, &si, NULL, &set_layout) != VK_SUCCESS) goto done;
    VkPipelineLayoutCreateInfo li = { .sType = VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
        .setLayoutCount = 1, .pSetLayouts = &set_layout };
    if (vkCreatePipelineLayout(c->device, &li, NULL, &layout) != VK_SUCCESS) goto done;
    VkDescriptorPoolSize ps = { VK_DESCRIPTOR_TYPE_STORAGE_BUFFER, 1 };
    VkDescriptorPoolCreateInfo pi = { .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
        .maxSets = 1, .poolSizeCount = 1, .pPoolSizes = &ps };
    if (vkCreateDescriptorPool(c->device, &pi, NULL, &pool) != VK_SUCCESS) goto done;
    VkDescriptorSet set;
    VkDescriptorSetAllocateInfo sai = { .sType = VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
        .descriptorPool = pool, .descriptorSetCount = 1, .pSetLayouts = &set_layout };
    if (vkAllocateDescriptorSets(c->device, &sai, &set) != VK_SUCCESS) goto done;
    VkDescriptorBufferInfo info = { .buffer = buffer, .offset = 0, .range = size };
    VkWriteDescriptorSet write = { .sType = VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
        .dstSet = set, .dstBinding = 0, .descriptorCount = 1, .descriptorType = VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
        .pBufferInfo = &info };
    vkUpdateDescriptorSets(c->device, 1, &write, 0, NULL);
    VkShaderModuleCreateInfo sci = { .sType = VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
        .codeSize = bytes, .pCode = words };
    if (vkCreateShaderModule(c->device, &sci, NULL, &shader) != VK_SUCCESS) goto done;
    VkComputePipelineCreateInfo ci = { .sType = VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,
        .stage = { .sType = VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO, .stage = VK_SHADER_STAGE_COMPUTE_BIT,
            .module = shader, .pName = "main" }, .layout = layout };
    c->pipeline_calls++;
    uint64_t create_start = monotonic_ns();
    if (vkCreateComputePipelines(c->device, c->cache, 1, &ci, NULL, &pipeline) != VK_SUCCESS) goto done;
    report_create("compute", create_start);
    VkCommandBufferAllocateInfo ai = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
        .commandPool = c->pool, .level = VK_COMMAND_BUFFER_LEVEL_PRIMARY, .commandBufferCount = 1 };
    if (vkAllocateCommandBuffers(c->device, &ai, &cb) != VK_SUCCESS) { cb = VK_NULL_HANDLE; goto done; }
    VkCommandBufferBeginInfo begin = { .sType = VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
        .flags = VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT };
    if (vkBeginCommandBuffer(cb, &begin) != VK_SUCCESS) goto done;
    vkCmdBindPipeline(cb, VK_PIPELINE_BIND_POINT_COMPUTE, pipeline);
    vkCmdBindDescriptorSets(cb, VK_PIPELINE_BIND_POINT_COMPUTE, layout, 0, 1, &set, 0, NULL);
    vkCmdDispatch(cb, 1, 1, 1);
    VkMemoryBarrier barrier = { .sType = VK_STRUCTURE_TYPE_MEMORY_BARRIER,
        .srcAccessMask = VK_ACCESS_SHADER_WRITE_BIT, .dstAccessMask = VK_ACCESS_HOST_READ_BIT };
    vkCmdPipelineBarrier(cb, VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT, VK_PIPELINE_STAGE_HOST_BIT,
        0, 1, &barrier, 0, NULL, 0, NULL);
    if (vkEndCommandBuffer(cb) != VK_SUCCESS) goto done;
    VkSubmitInfo submit = { .sType = VK_STRUCTURE_TYPE_SUBMIT_INFO, .commandBufferCount = 1, .pCommandBuffers = &cb };
    if (vkQueueSubmit(c->queue, 1, &submit, VK_NULL_HANDLE) != VK_SUCCESS ||
        vkQueueWaitIdle(c->queue) != VK_SUCCESS) goto done;
    if (vkMapMemory(c->device, mem, 0, size, 0, &mapped) != VK_SUCCESS) goto done;
    ok = memcmp(mapped, expected, (size_t)size) == 0;
    if (!ok) {
        const uint32_t *actual = mapped;
        for (uint32_t i=0; i<count; ++i)
            if (actual[i] != expected[i]) fprintf(stderr, "Lane %u: %u expected %u\n", i, actual[i], expected[i]);
    } else fprintf(stderr, "Translated output: %u words matched\n", count);
    vkUnmapMemory(c->device, mem);
done:
    if (cb) vkFreeCommandBuffers(c->device, c->pool, 1, &cb);
    if (pipeline) vkDestroyPipeline(c->device, pipeline, NULL);
    if (shader) vkDestroyShaderModule(c->device, shader, NULL);
    if (layout) vkDestroyPipelineLayout(c->device, layout, NULL);
    if (pool) vkDestroyDescriptorPool(c->device, pool, NULL);
    if (set_layout) vkDestroyDescriptorSetLayout(c->device, set_layout, NULL);
    if (buffer) vkDestroyBuffer(c->device, buffer, NULL);
    budget_free(c, mem, charge);
    smoke_close(c);
    return ok;
}

int vector_result_test(const uint32_t *words, size_t bytes, const uint32_t *expected, uint32_t count) {
    return buffer_result_test(words, bytes, NULL, expected, count);
}

int dynamic_result_test(const uint32_t *words, size_t bytes, const uint32_t *expected, uint32_t input) {
    uint32_t initial[33] = {0};
    initial[32] = input;
    return buffer_result_test(words, bytes, initial, expected, 33);
}

int memory_result_test(const uint32_t *words, size_t bytes) {
    const uint32_t initial[2] = {37, UINT32_MAX};
    const uint32_t expected[2] = {37,42};
    return buffer_result_test(words, bytes, initial, expected, 2);
}

int scalar_result_test(const uint32_t *words, size_t bytes, uint32_t expected) {
    return vector_result_test(words, bytes, &expected, 1);
}
