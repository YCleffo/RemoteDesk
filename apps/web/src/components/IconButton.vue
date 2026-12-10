<script setup lang="ts">
import type { SolarIcon as Icon } from '../solar'
import SolarIcon from './SolarIcon.vue'

defineProps<{ icon: Icon; label: string }>()
</script>

<template>
  <button type="button" class="icon-button" :aria-label="label" :title="label"><SolarIcon :name="icon" /></button>
</template>
