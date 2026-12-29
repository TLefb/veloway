import { useEffect, useRef } from "react";

export interface UseModalDialogOptions {
  open: boolean;
  onClose: () => void;
  lightDismiss?: boolean;
  preventClose?: boolean;
}

export function useModalDialog({
  open,
  onClose,
  lightDismiss = true,
  preventClose = false,
}: UseModalDialogOptions) {
  const dialogRef = useRef<HTMLDialogElement | null>(null);
  const onCloseRef = useRef(onClose);
  onCloseRef.current = onClose;
  const preventCloseRef = useRef(preventClose);
  preventCloseRef.current = preventClose;

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) {
      return;
    }

    if (open && !dialog.open) {
      dialog.showModal();
      const target = dialog.querySelector<HTMLElement>("[data-autofocus]");
      if (target && !target.hasAttribute("disabled")) {
        target.focus({ preventScroll: true });
      }
    } else if (!open && dialog.open) {
      dialog.close();
    }
  }, [open]);

  useEffect(() => {
    const dialog = dialogRef.current;
    if (!dialog) {
      return;
    }

    const handleCancel = (event: Event) => {
      if (preventCloseRef.current) {
        event.preventDefault();
      }
    };

    const handleClose = () => {
      if (preventCloseRef.current) {
        if (!dialog.open) {
          dialog.showModal();
        }
        return;
      }
      dialog.returnValue = "";
      onCloseRef.current();
    };

    dialog.addEventListener("cancel", handleCancel);
    dialog.addEventListener("close", handleClose);

    let cleanupFallback: (() => void) | undefined;

    if (
      lightDismiss &&
      !preventClose &&
      typeof HTMLDialogElement !== "undefined" &&
      !("closedBy" in HTMLDialogElement.prototype)
    ) {
      let pressedOutside = false;

      const isOutside = (event: PointerEvent) => {
        const rect = dialog.getBoundingClientRect();
        return (
          event.clientX < rect.left ||
          event.clientX > rect.right ||
          event.clientY < rect.top ||
          event.clientY > rect.bottom
        );
      };

      const handlePointerDown = (event: PointerEvent) => {
        pressedOutside = isOutside(event);
      };

      const handlePointerUp = (event: PointerEvent) => {
        if (
          !preventCloseRef.current &&
          pressedOutside &&
          isOutside(event) &&
          dialog.open
        ) {
          dialog.close();
        }
        pressedOutside = false;
      };

      dialog.addEventListener("pointerdown", handlePointerDown);
      dialog.addEventListener("pointerup", handlePointerUp);

      cleanupFallback = () => {
        dialog.removeEventListener("pointerdown", handlePointerDown);
        dialog.removeEventListener("pointerup", handlePointerUp);
      };
    }

    return () => {
      dialog.removeEventListener("cancel", handleCancel);
      dialog.removeEventListener("close", handleClose);
      if (cleanupFallback) {
        cleanupFallback();
      }
    };
  }, [lightDismiss, preventClose]);

  const dialogProps: Record<string, string> = preventClose
    ? { closedby: "none" }
    : lightDismiss
      ? { closedby: "any" }
      : { closedby: "closerequest" };

  return { dialogRef, dialogProps };
}
