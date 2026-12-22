
    // --- What belongs to which kind of element -------------------------------
    // The engine and the files above give everything to all elements. Pages define
    // elements of their own, with members of the same names, so here everything moves
    // to where the standards have it. Everything that isn't listed is for all elements.
    const homes = {
        HTMLAnchorElement: "charset download hash host hostname href name origin password pathname port protocol referrerPolicy rel search target " +
            "text type username",
        HTMLElement: "accessKey autocapitalize autofocus blur click contentEditable dataset dir draggable enterKeyHint focus hidden inert " +
            "innerText inputMode isContentEditable lang nonce offsetHeight offsetLeft offsetParent offsetTop offsetWidth outerText spellcheck style tabIndex " +
            "title",
        HTMLAreaElement: "alt download hash host hostname href origin password pathname port protocol referrerPolicy rel search target username",
        HTMLMediaElement: "HAVE_CURRENT_DATA HAVE_ENOUGH_DATA HAVE_FUTURE_DATA HAVE_METADATA HAVE_NOTHING NETWORK_EMPTY NETWORK_IDLE " +
            "NETWORK_LOADING NETWORK_NO_SOURCE autoplay buffered canPlayType controls crossOrigin currentSrc currentTime " +
            "defaultMuted defaultPlaybackRate duration ended error fastSeek load loading loop mediaKeys muted networkState pause " +
            "paused play playbackRate played preservesPitch readyState seekable seeking src volume",
        HTMLBaseElement: "href target",
        HTMLBodyElement: "text",
        HTMLButtonElement: "checkValidity disabled form labels name reportValidity setCustomValidity type validationMessage validity value " +
            "willValidate",
        HTMLCanvasElement: "height width",
        HTMLDataElement: "value",
        HTMLDataListElement: "options",
        HTMLDetailsElement: "name open",
        HTMLDialogElement: "close open show showModal",
        HTMLFieldSetElement: "checkValidity disabled elements form name reportValidity setCustomValidity type validationMessage validity " +
            "willValidate",
        HTMLFormElement: "action autocomplete checkValidity elements enctype method name noValidate rel reportValidity requestSubmit reset " +
            "submit target",
        HTMLHRElement: "size width",
        HTMLIFrameElement: "allow height loading name referrerPolicy src srcdoc width",
        HTMLImageElement: "alt complete crossOrigin currentSrc decode decoding height loading name naturalHeight naturalWidth referrerPolicy " +
            "sizes src srcset width",
        HTMLInputElement: "accept alt autocomplete checkValidity checked defaultValue disabled files form height labels max maxLength min " +
            "minLength multiple name pattern placeholder readOnly reportValidity required select selectionEnd selectionStart " +
            "setCustomValidity setSelectionRange size src step type validationMessage validity value width willValidate",
        HTMLModElement: "cite",
        HTMLLabelElement: "form htmlFor",
        HTMLLegendElement: "form",
        HTMLLIElement: "type value",
        HTMLLinkElement: "as charset crossOrigin disabled href integrity media referrerPolicy rel sheet sizes target type",
        HTMLMapElement: "name",
        HTMLMetaElement: "content httpEquiv media name",
        HTMLMeterElement: "labels max min value",
        HTMLObjectElement: "checkValidity form height name reportValidity setCustomValidity type validationMessage validity width willValidate",
        HTMLOListElement: "reversed type",
        HTMLOptGroupElement: "disabled label",
        HTMLOptionElement: "disabled form index label selected text value",
        HTMLOutputElement: "checkValidity defaultValue form htmlFor labels name reportValidity setCustomValidity type validationMessage validity " +
            "value willValidate",
        HTMLParamElement: "name type value",
        HTMLPreElement: "width",
        HTMLProgressElement: "labels max value",
        HTMLQuoteElement: "cite",
        HTMLScriptElement: "async charset crossOrigin defer htmlFor integrity noModule referrerPolicy src text type",
        HTMLSelectElement: "add autocomplete checkValidity disabled form labels multiple name options reportValidity required selectedIndex " +
            "selectedOptions setCustomValidity size type validationMessage validity value willValidate",
        HTMLSlotElement: "assign assignedElements assignedNodes name",
        HTMLSourceElement: "height media sizes src srcset type width",
        HTMLStyleElement: "disabled media sheet type",
        HTMLTableElement: "rows width",
        HTMLTableColElement: "width",
        HTMLTableSectionElement: "rows",
        HTMLTableCellElement: "colSpan height rowSpan scope width",
        HTMLTemplateElement: "content htmlFor",
        HTMLTextAreaElement: "autocomplete checkValidity cols defaultValue disabled form labels maxLength minLength name placeholder readOnly " +
            "reportValidity required rows select selectionEnd selectionStart setCustomValidity setSelectionRange type " +
            "validationMessage validity value willValidate wrap",
        HTMLTitleElement: "text",
        HTMLTrackElement: "kind label readyState src srclang",
        HTMLUListElement: "type",
        HTMLVideoElement: "getVideoPlaybackQuality height playsInline poster videoHeight videoWidth width",
        HTMLEmbedElement: "height name src type width",
        HTMLMarqueeElement: "height loop width",
        SVGSVGElement: "height width",
        SVGElement: "autofocus blur dataset focus nonce style tabIndex",
    };
    const moved = new Set();
    for (const [name, members] of Object.entries(homes)) {
        const { prototype } = globalThis[name];
        for (const member of members.split(" ")) {
            const own = Object.getOwnPropertyDescriptor(elementProto, member);
            if (!own) continue;
            moved.add(member);
            Object.defineProperty(prototype, member, own);
        }
    }
    for (const member of moved) delete elementProto[member];
    trees.kinds(kinds);
