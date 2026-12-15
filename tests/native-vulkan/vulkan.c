/* SPDX-License-Identifier: GPL-3.0-or-later
 * Native Vulkan smoke test helper. Original synthetic workload only. */
#include <vulkan/vulkan.h>
#include <stdint.h>
#include <stdlib.h>
#include <stdio.h>
#include <string.h>

typedef struct {
    VkInstance instance;
    VkDevice device;
    VkQueue queue;
    VkCommandPool pool;
    VkPipelineLayout layout;
} SmokeContext;

typedef struct {
    VkPipeline pipeline;
} SmokePipeline;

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
            if (props[j].queueCount && (props[j].queueFlags & VK_QUEUE_COMPUTE_BIT)) {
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
