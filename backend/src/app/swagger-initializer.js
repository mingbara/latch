// Use the same origin for the API document, interactive calls, and session cookie.
window.addEventListener("load", () => {
    SwaggerUIBundle({
        url: "/api-docs/openapi.json",
        dom_id: "#swagger-ui",
        deepLinking: true,
        validatorUrl: null,
        queryConfigEnabled: false,
        presets: [SwaggerUIBundle.presets.apis],
        parameterMacro: (_operation, parameter) => {
            if (parameter.in !== "header") {
                return undefined;
            }
            switch (parameter.name.toLowerCase()) {
                case "origin":
                    return window.location.origin;
                case "x-csrf-protection":
                    return "1";
                default:
                    return undefined;
            }
        },
        requestInterceptor: (request) => {
            const target = new URL(request.url, window.location.origin);
            if (target.origin !== window.location.origin) {
                throw new Error("API requests must use this origin");
            }

            const method = (request.method ?? "GET").toUpperCase();
            if (["POST", "PUT", "PATCH", "DELETE"].includes(method)) {
                for (const name of Object.keys(request.headers)) {
                    if (["origin", "x-csrf-protection"].includes(name.toLowerCase())) {
                        delete request.headers[name];
                    }
                }
                request.headers["X-CSRF-Protection"] = "1";
            }

            request.credentials = "same-origin";
            request.redirect = "error";
            return request;
        }
    });
});
