// A Vulkan layer that writes down every image a browser makes. What Skia needs beside the tiles of a page (a blur, a mask, a group that
// is mixed as one) is told nowhere else, and on the phone it is what holds a frame up. smooth.mjs --surfaces builds and loads it.
//   one line for each image: microseconds (the clock of Chrome's traces) format width height samples
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <time.h>

typedef void (*Fn)(void);
typedef Fn (*Get)(void *, const char *);
struct link { struct link *next; Get instance, device; };
struct chain { int type; const struct chain *next; int function; struct link *link; };
struct image { int type; const void *next; int flags, kind, format; uint32_t w, h, d, mips, layers; int samples; };

static Get instance_get, device_get;
static void *instance;
static __thread int inside; // the loader may put a layer into both of its chains

static struct link *take(const struct chain *c, int type) {
  while (c && (c->type != type || c->function)) c = c->next;
  struct link *l = c->link;
  ((struct chain *)c)->link = l->next;
  return l;
}
static int make_instance(const struct chain *info, const void *a, void **out) {
  struct link *l = take(info->next, 47);
  instance_get = l->instance;
  int r = ((int (*)(const void *, const void *, void **))instance_get(0, "vkCreateInstance"))(info, a, out);
  instance = *out;
  return r;
}
static int make_device(void *p, const struct chain *info, const void *a, void **out) {
  struct link *l = take(info->next, 48);
  device_get = l->device;
  return ((int (*)(void *, const void *, const void *, void **))l->instance(instance, "vkCreateDevice"))(p, info, a, out);
}
static int make_image(void *d, const struct image *i, const void *a, void *out) {
  static FILE *f;
  if (!f && (f = fopen(getenv("SURFACES"), "a"))) setvbuf(f, 0, _IOLBF, 0);
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  if (f && !inside) fprintf(f, "%ld %d %u %u %d\n", t.tv_sec * 1000000L + t.tv_nsec / 1000, i->format, i->w, i->h, i->samples);
  inside++;
  int r = ((int (*)(void *, const void *, const void *, void *))device_get(d, "vkCreateImage"))(d, i, a, out);
  inside--;
  return r;
}

Fn vkGetDeviceProcAddr(void *d, const char *n) {
  if (!strcmp(n, "vkGetDeviceProcAddr")) return (Fn)vkGetDeviceProcAddr;
  if (!strcmp(n, "vkCreateImage")) return (Fn)make_image;
  return device_get(d, n);
}
Fn vkGetInstanceProcAddr(void *i, const char *n) {
  if (!strcmp(n, "vkGetInstanceProcAddr")) return (Fn)vkGetInstanceProcAddr;
  if (!strcmp(n, "vkCreateInstance")) return (Fn)make_instance;
  if (!strcmp(n, "vkCreateDevice")) return (Fn)make_device;
  if (!strcmp(n, "vkGetDeviceProcAddr")) return (Fn)vkGetDeviceProcAddr;
  if (!strcmp(n, "vkCreateImage")) return (Fn)make_image;
  return instance_get ? instance_get(i, n) : 0;
}
