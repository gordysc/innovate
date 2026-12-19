<script setup lang="ts">
import { withBase } from 'vitepress'

defineProps<{
  name: string
  alt: string
  caption?: string
  eager?: boolean
}>()
</script>

<template>
  <figure class="inn-shot">
    <div class="inn-shot-frame">
      <img
        class="inn-shot-dark"
        :src="withBase(`/screenshots/${name}-dark.webp`)"
        :alt="alt"
        width="2560"
        height="1600"
        :loading="eager ? 'eager' : 'lazy'"
        decoding="async"
      />
      <img
        class="inn-shot-light"
        :src="withBase(`/screenshots/${name}-light.webp`)"
        :alt="alt"
        width="2560"
        height="1600"
        :loading="eager ? 'eager' : 'lazy'"
        decoding="async"
      />
    </div>
    <figcaption v-if="caption" class="inn-shot-caption">{{ caption }}</figcaption>
  </figure>
</template>
