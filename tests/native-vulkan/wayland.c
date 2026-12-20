/* SPDX-License-Identifier: GPL-3.0-or-later
 * Independent native Wayland Vulkan WSI probe; FIFO presentation timing. */
#include <SDL2/SDL.h>
#include <SDL2/SDL_vulkan.h>
#include <vulkan/vulkan.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#define CHECK(x) do { VkResult r_=(x); if(r_!=VK_SUCCESS){fprintf(stderr,"%s: %d\n",#x,(int)r_);goto done;} }while(0)
static int compare_ticks(const void *a, const void *b) {
    Uint64 x = *(const Uint64 *)a, y = *(const Uint64 *)b;
    return (x > y) - (x < y);
}

int main(void) {
    SDL_Window *win=NULL;
    VkInstance instance=VK_NULL_HANDLE;
    VkSurfaceKHR surface=VK_NULL_HANDLE;
    VkDevice device=VK_NULL_HANDLE;
    VkSwapchainKHR swap=VK_NULL_HANDLE;
    VkCommandPool pool=VK_NULL_HANDLE;
    VkSemaphore acquired=VK_NULL_HANDLE;
    VkSemaphore *rendered=NULL;
    uint32_t semaphore_count=0;
    VkPhysicalDevice *devices=NULL;
    VkSurfaceFormatKHR *formats=NULL;
    VkImage *images=NULL;
    const char **extensions=NULL;
    int ok=0;
    if(SDL_Init(SDL_INIT_VIDEO)!=0){fprintf(stderr,"SDL: %s\n",SDL_GetError());goto done;}
    if(!SDL_GetCurrentVideoDriver()||strcmp(SDL_GetCurrentVideoDriver(),"wayland")) goto done;
    win=SDL_CreateWindow("Blohsh Vulkan WSI",SDL_WINDOWPOS_UNDEFINED,SDL_WINDOWPOS_UNDEFINED,128,128,SDL_WINDOW_VULKAN);
    if(!win){fprintf(stderr,"Window: %s\n",SDL_GetError());goto done;}
    unsigned count=0;
    if(!SDL_Vulkan_GetInstanceExtensions(win,&count,NULL)||!count)goto done;
    extensions=calloc(count,sizeof *extensions);
    if(!extensions||!SDL_Vulkan_GetInstanceExtensions(win,&count,extensions))goto done;
    VkApplicationInfo app={.sType=VK_STRUCTURE_TYPE_APPLICATION_INFO,.pApplicationName="Blohsh WSI",.apiVersion=VK_API_VERSION_1_0};
    VkInstanceCreateInfo ii={.sType=VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,.pApplicationInfo=&app,.enabledExtensionCount=count,.ppEnabledExtensionNames=extensions};
    CHECK(vkCreateInstance(&ii,NULL,&instance));
    if(!SDL_Vulkan_CreateSurface(win,instance,&surface)){fprintf(stderr,"Surface: %s\n",SDL_GetError());goto done;}
    uint32_t n=0;
    CHECK(vkEnumeratePhysicalDevices(instance,&n,NULL));
    if(!n)goto done;
    devices=calloc(n,sizeof *devices);if(!devices)goto done;
    CHECK(vkEnumeratePhysicalDevices(instance,&n,devices));
    VkPhysicalDevice physical=VK_NULL_HANDLE;
    uint32_t family=0;
    for(uint32_t i=0;i<n&&!physical;++i){
        VkPhysicalDeviceProperties props;
        vkGetPhysicalDeviceProperties(devices[i],&props);
        const char *strict=getenv("SMOKE_REQUIRE_1660_SUPER");
        if(strict&&strcmp(strict,"1")==0&&(props.vendorID!=0x10de||
            props.deviceType!=VK_PHYSICAL_DEVICE_TYPE_DISCRETE_GPU||
            !strstr(props.deviceName,"GTX 1660 SUPER")))continue;
        uint32_t qn=0;vkGetPhysicalDeviceQueueFamilyProperties(devices[i],&qn,NULL);
        VkQueueFamilyProperties *qs=calloc(qn,sizeof *qs);if(!qs)continue;
        vkGetPhysicalDeviceQueueFamilyProperties(devices[i],&qn,qs);
        for(uint32_t j=0;j<qn;++j){
            VkBool32 present=VK_FALSE;
            if(qs[j].queueCount&&(qs[j].queueFlags&VK_QUEUE_GRAPHICS_BIT)&&
                vkGetPhysicalDeviceSurfaceSupportKHR(devices[i],j,surface,&present)==VK_SUCCESS&&present){
                physical=devices[i];family=j;break;
            }
        }
        free(qs);
    }
    if(!physical){fprintf(stderr,"No graphics/present queue\n");goto done;}
    VkPhysicalDeviceProperties props;vkGetPhysicalDeviceProperties(physical,&props);
    fprintf(stderr,"Wayland Vulkan device: %s\n",props.deviceName);
    float priority=1;
    VkDeviceQueueCreateInfo qi={.sType=VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,.queueFamilyIndex=family,.queueCount=1,.pQueuePriorities=&priority};
    const char *swap_ext=VK_KHR_SWAPCHAIN_EXTENSION_NAME;
    VkDeviceCreateInfo di={.sType=VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,.queueCreateInfoCount=1,.pQueueCreateInfos=&qi,.enabledExtensionCount=1,.ppEnabledExtensionNames=&swap_ext};
    CHECK(vkCreateDevice(physical,&di,NULL,&device));
    VkQueue queue;vkGetDeviceQueue(device,family,0,&queue);
    VkSurfaceCapabilitiesKHR caps;CHECK(vkGetPhysicalDeviceSurfaceCapabilitiesKHR(physical,surface,&caps));
    if(!(caps.supportedUsageFlags&VK_IMAGE_USAGE_TRANSFER_DST_BIT)){fprintf(stderr,"Surface lacks transfer destination usage\n");goto done;}
    n=0;CHECK(vkGetPhysicalDeviceSurfaceFormatsKHR(physical,surface,&n,NULL));if(!n)goto done;
    formats=calloc(n,sizeof *formats);if(!formats)goto done;
    CHECK(vkGetPhysicalDeviceSurfaceFormatsKHR(physical,surface,&n,formats));
    VkSurfaceFormatKHR fmt=formats[0];
    if(fmt.format==VK_FORMAT_UNDEFINED)fmt.format=VK_FORMAT_B8G8R8A8_UNORM;
    for(uint32_t i=0;i<n;++i)if(formats[i].format==VK_FORMAT_B8G8R8A8_UNORM){fmt=formats[i];break;}
    VkExtent2D extent=caps.currentExtent;
    if(extent.width==UINT32_MAX){
        int w,h;SDL_Vulkan_GetDrawableSize(win,&w,&h);if(w<=0||h<=0)goto done;
        extent.width=(uint32_t)w;extent.height=(uint32_t)h;
        if(extent.width<caps.minImageExtent.width)extent.width=caps.minImageExtent.width;
        if(extent.height<caps.minImageExtent.height)extent.height=caps.minImageExtent.height;
        if(extent.width>caps.maxImageExtent.width)extent.width=caps.maxImageExtent.width;
        if(extent.height>caps.maxImageExtent.height)extent.height=caps.maxImageExtent.height;
    }
    if(!extent.width||!extent.height)goto done;
    uint32_t image_count=caps.minImageCount;
    if(!caps.maxImageCount||image_count<caps.maxImageCount)++image_count;
    VkCompositeAlphaFlagBitsKHR alpha=VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR;
    if(!(caps.supportedCompositeAlpha&alpha))alpha=(VkCompositeAlphaFlagBitsKHR)(caps.supportedCompositeAlpha&(~caps.supportedCompositeAlpha+1u));
    VkSwapchainCreateInfoKHR si={.sType=VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR,.surface=surface,.minImageCount=image_count,
        .imageFormat=fmt.format,.imageColorSpace=fmt.colorSpace,.imageExtent=extent,.imageArrayLayers=1,
        .imageUsage=VK_IMAGE_USAGE_TRANSFER_DST_BIT,.imageSharingMode=VK_SHARING_MODE_EXCLUSIVE,
        .preTransform=caps.currentTransform,.compositeAlpha=alpha,.presentMode=VK_PRESENT_MODE_FIFO_KHR,.clipped=VK_TRUE};
    CHECK(vkCreateSwapchainKHR(device,&si,NULL,&swap));
    n=0;CHECK(vkGetSwapchainImagesKHR(device,swap,&n,NULL));if(!n)goto done;
    images=calloc(n,sizeof *images);if(!images)goto done;
    CHECK(vkGetSwapchainImagesKHR(device,swap,&n,images));
    VkSemaphoreCreateInfo sem={.sType=VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO};
    CHECK(vkCreateSemaphore(device,&sem,NULL,&acquired));
    // Present completion is tied to reacquiring that swapchain image.
    rendered=calloc(n,sizeof *rendered);
    if(!rendered)goto done;
    for(;semaphore_count<n;++semaphore_count){
        CHECK(vkCreateSemaphore(device,&sem,NULL,&rendered[semaphore_count]));
    }
    VkCommandPoolCreateInfo pi={.sType=VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,.queueFamilyIndex=family};
    CHECK(vkCreateCommandPool(device,&pi,NULL,&pool));
    VkCommandBuffer cb;VkCommandBufferAllocateInfo ai={.sType=VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,.commandPool=pool,.level=VK_COMMAND_BUFFER_LEVEL_PRIMARY,.commandBufferCount=1};
    CHECK(vkAllocateCommandBuffers(device,&ai,&cb));
    enum { FRAME_COUNT = 120 };
    Uint64 ticks[FRAME_COUNT];
    for (unsigned frame=0;frame<FRAME_COUNT;++frame) {
        Uint64 begin_ticks=SDL_GetPerformanceCounter();
        CHECK(vkResetCommandPool(device,pool,0));
        uint32_t index;
        VkResult acquire=vkAcquireNextImageKHR(device,swap,UINT64_C(5000000000),acquired,VK_NULL_HANDLE,&index);
        if(acquire!=VK_SUCCESS&&acquire!=VK_SUBOPTIMAL_KHR){fprintf(stderr,"Acquire: %d\n",acquire);goto done;}
        VkCommandBufferBeginInfo begin={.sType=VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,.flags=VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT};
        CHECK(vkBeginCommandBuffer(cb,&begin));
        VkImageSubresourceRange range={VK_IMAGE_ASPECT_COLOR_BIT,0,1,0,1};
        VkImageMemoryBarrier barrier={.sType=VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,.dstAccessMask=VK_ACCESS_TRANSFER_WRITE_BIT,
            .oldLayout=VK_IMAGE_LAYOUT_UNDEFINED,.newLayout=VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
            .srcQueueFamilyIndex=VK_QUEUE_FAMILY_IGNORED,.dstQueueFamilyIndex=VK_QUEUE_FAMILY_IGNORED,.image=images[index],.subresourceRange=range};
        vkCmdPipelineBarrier(cb,VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT,VK_PIPELINE_STAGE_TRANSFER_BIT,0,0,NULL,0,NULL,1,&barrier);
        VkClearColorValue color={.float32={0.1f,0.8f,0.2f,1}};
        vkCmdClearColorImage(cb,images[index],VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,&color,1,&range);
        barrier.srcAccessMask=VK_ACCESS_TRANSFER_WRITE_BIT;barrier.dstAccessMask=0;
        barrier.oldLayout=VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL;barrier.newLayout=VK_IMAGE_LAYOUT_PRESENT_SRC_KHR;
        vkCmdPipelineBarrier(cb,VK_PIPELINE_STAGE_TRANSFER_BIT,VK_PIPELINE_STAGE_BOTTOM_OF_PIPE_BIT,0,0,NULL,0,NULL,1,&barrier);
        CHECK(vkEndCommandBuffer(cb));
        VkPipelineStageFlags stage=VK_PIPELINE_STAGE_TRANSFER_BIT;
        VkSubmitInfo submit={.sType=VK_STRUCTURE_TYPE_SUBMIT_INFO,.waitSemaphoreCount=1,.pWaitSemaphores=&acquired,.pWaitDstStageMask=&stage,
            .commandBufferCount=1,.pCommandBuffers=&cb,.signalSemaphoreCount=1,.pSignalSemaphores=&rendered[index]};
        CHECK(vkQueueSubmit(queue,1,&submit,VK_NULL_HANDLE));
        VkPresentInfoKHR present={.sType=VK_STRUCTURE_TYPE_PRESENT_INFO_KHR,.waitSemaphoreCount=1,.pWaitSemaphores=&rendered[index],
            .swapchainCount=1,.pSwapchains=&swap,.pImageIndices=&index};
        VkResult result=vkQueuePresentKHR(queue,&present);
        if(result!=VK_SUCCESS&&result!=VK_SUBOPTIMAL_KHR){fprintf(stderr,"Present: %d\n",result);goto done;}
        CHECK(vkQueueWaitIdle(queue));
        SDL_PumpEvents();
        ticks[frame]=SDL_GetPerformanceCounter()-begin_ticks;
    }
    qsort(ticks,FRAME_COUNT,sizeof *ticks,compare_ticks);
    double ms=1000.0/(double)SDL_GetPerformanceFrequency();
    fprintf(stderr,"Wayland FIFO %ux%u synthetic frames=%d p50_ms=%.3f p99_ms=%.3f max_ms=%.3f\n",
            extent.width,extent.height,FRAME_COUNT,ticks[59]*ms,ticks[118]*ms,ticks[119]*ms);
    ok=1;
done:
    if(device){
        (void)vkDeviceWaitIdle(device);
        if(pool)vkDestroyCommandPool(device,pool,NULL);
        for(uint32_t i=0;i<semaphore_count;++i)vkDestroySemaphore(device,rendered[i],NULL);
        if(acquired)vkDestroySemaphore(device,acquired,NULL);
        if(swap)vkDestroySwapchainKHR(device,swap,NULL);
        vkDestroyDevice(device,NULL);
    }
    if(surface)vkDestroySurfaceKHR(instance,surface,NULL);
    if(instance)vkDestroyInstance(instance,NULL);
    if(win)SDL_DestroyWindow(win);
    SDL_Quit();free(rendered);free(extensions);free(devices);free(formats);free(images);
    return ok?0:1;
}
