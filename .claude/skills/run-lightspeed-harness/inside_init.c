// Starts inside.swift when the driver loads it into the test copy of the app.
extern void lsh_inside_init(void);

__attribute__((constructor)) static void start(void) { lsh_inside_init(); }
