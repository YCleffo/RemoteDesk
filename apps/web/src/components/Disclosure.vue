<script setup lang="ts">
import type { SolarIcon as Icon } from '../solar'
import SolarIcon from './SolarIcon.vue'

defineProps<{ label: string; icon: Icon }>()
</script>

<template>
  <details class="disclosure">
    <summary>
      <SolarIcon :name="icon" />
      <span>{{ label }}</span>
      <SolarIcon name="chevron" class="disclosure-chevron" />
    </summary>
    <div class="disclosure-body"><slot /></div>
  </details>
</template>
