import { loadComputerSource } from './native-assets';
import { EASYHUB_BOUNDED_UIA_CSHARP, EASYHUB_HOST_CSHARP } from './native-source';

export const PS_SESSION = loadComputerSource('session.ps1')
  .replace('@@EASYHUB_HOST_CSHARP@@', () => EASYHUB_HOST_CSHARP)
  .replace('@@EASYHUB_BOUNDED_UIA_CSHARP@@', () => EASYHUB_BOUNDED_UIA_CSHARP);
