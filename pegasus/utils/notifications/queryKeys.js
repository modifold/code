export const notificationQueryKeys = {
    all: ["notifications"],
    listRoot: ["notifications", "list"],
    listForViewer: (userKey) => ["notifications", "list", userKey || "current"],
    list: ({ userKey, tzOffset }) => ["notifications", "list", userKey || "current", { tzOffset }],
    unreadCountRoot: ["notifications", "unread-count"],
    unreadCount: (userKey) => ["notifications", "unread-count", userKey || "current"],
};