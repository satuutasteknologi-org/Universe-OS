/* ============================================================================
 * spinner.h -- Progressive arc-ring spinner component
 *
 * Windows 11-style breathing spinner: a dynamic arc that rotates while its
 * sweep angle oscillates (stretching and shrinking).  Pure integer math,
 * no FPU -- safe for any context.
 *
 * Usage (boot splash integration):
 *   spinner_init(cx, cy, radius, stroke, color);
 *   spinner_start();          // registers the timer tick callback (10 ticks)
 *   spinner_advance();        // optional manual keep-alive frame
 *   ...boot sequence...
 *   spinner_stop();           // unregisters the timer tick callback
 *
 * Part of the Progressive Spinner component (TODO-010.97).
 * ============================================================================ */

#pragma once

#include "kernel/types.h"

/* ---- Initialization ---- */

/* Background painter hook: repaints a rectangle of the splash background
 * into an arbitrary pixel buffer. Registered by boot_splash.c so the
 * spinner's clear step restores the procedural scene (gradient + glow +
 * stars) instead of punching a black box through it. Runs in ISR context
 * from spinner_advance(): implementations must be pure integer math over
 * the given buffer -- no allocation, no locks, no serial output. Passing
 * NULL restores the stock black-box clear. */
typedef void (*spinner_bg_painter_t)(uint32_t *buf, uint32_t buf_w, uint32_t buf_h,
                                     int32_t x, int32_t y, int32_t w, int32_t h);
void spinner_set_bg_painter(spinner_bg_painter_t paint);

/* Set up the spinner at position (cx, cy) with given dimensions and color.
 * Does NOT start animation -- call spinner_start() when ready. */
void spinner_init(int32_t cx, int32_t cy,
                  int32_t radius, int32_t stroke,
                  uint32_t color);

/* ---- Animation control ---- */

/* Mark spinner active and register spinner_advance as the SINGLETON timer
 * tick callback at 10 ticks (~10fps at 100Hz). Non-blocking. The spinner
 * owns the tick-callback slot from here until spinner_stop() -- registering
 * another callback overwrites the spinner's and kills ISR-driven animation. */
void spinner_start(void);

/* Advance one animation frame: render + swap bounding rect.
 * Normally fired from the timer tick ISR; manual calls from thread context
 * (boot_splash_tick) are a keep-alive for interrupt-light phases and are
 * reentrancy-guarded against the ISR. No-op if spinner is not active. */
void spinner_advance(void);

/* Mark spinner inactive and unregister the timer tick callback.
 * Leaves the last frame on screen -- caller should clear if needed. */
void spinner_stop(void);

/* ---- Rendering helpers ---- */

/* Draw one frame of the spinner at the given fade level (0–255).
 * Used during boot splash fade-in/fade-out sequences.
 * Purely a render call -- caller must fb_swap_rect() afterwards. */
void spinner_draw_faded(uint8_t fade);

/* Return the bounding box of the spinner area (for fb_swap_rect). */
void spinner_get_bounds(uint32_t *out_x, uint32_t *out_y,
                        uint32_t *out_w, uint32_t *out_h);

/* ---- State query ---- */

/* Returns 1 if the spinner is currently animating, 0 otherwise. */
int spinner_is_active(void);
