<svg xmlns="http://www.w3.org/2000/svg" width="512" height="512" viewBox="0 0 512 512">
  <title>Patch</title>
  <desc>Patch's Module on a dark tile: a pale socket unit with a theme-accent plug-in unit seated into it, each piece with a hard shadow.</desc>
  <defs>
    <linearGradient id="main" x1="0" y1="0" x2="1" y2="1">
      <stop stop-color="{{ icon_main }}"/>
      <stop offset="1" stop-color="{{ icon_main_end }}"/>
    </linearGradient>
    <!-- Socket Unit (23u square with 7u x 8u notch, u = 6). -->
    <path id="socket" d="M143.2 187H266.8A7.2 7.2 0 0 1 274 194.2V232H234.4A2.4 2.4 0 0 0 232 234.4V277.6A2.4 2.4 0 0 0 234.4 280H274V317.8A7.2 7.2 0 0 1 266.8 325H143.2A7.2 7.2 0 0 1 136 317.8V194.2A7.2 7.2 0 0 1 143.2 187Z"/>
    <!-- Plug pin (8u x 6u) and Plug-in Unit (15u square). -->
    <g id="plug">
      <rect x="238" y="238" width="54" height="36" rx="2.4"/>
      <rect x="286" y="211" width="90" height="90" rx="7.2"/>
    </g>
  </defs>
  <g transform="translate(256 256) scale(1.2) translate(-256 -256)">
    <!-- The tile; one hard shadow, as Hype's slides. -->
    <rect x="84" y="84" width="344" height="344" rx="24" fill="{{ icon_shadow }}" transform="translate(0 8)"/>
    <rect x="84" y="84" width="344" height="344" rx="24" fill="{{ icon_body }}" stroke="{{ icon_edge }}" stroke-width="3"/>
    <!-- The Module: socket unit and plug-in unit. -->
    <use href="#socket" fill="{{ icon_shadow }}" transform="translate(0 6)"/>
    <use href="#socket" fill="{{ icon_paper }}"/>
    <use href="#plug" fill="{{ icon_shadow }}" transform="translate(0 6)"/>
    <use href="#plug" fill="url(#main)"/>
  </g>
</svg>
